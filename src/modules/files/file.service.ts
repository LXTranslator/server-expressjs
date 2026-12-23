import logger from '../../core/logger';
import { File, TranslationKey } from '../../infrastructure/database/models';
import { MASTER_LANG_CODE } from '../../infrastructure/database/models/file';
import { BadRequestError, ConflictError, NotFoundError } from '../../core/errors';
import { persistRawUpload, removeRawUpload } from './file.archive';
import { assertLangCode } from './file.content';
import { processFile } from './file.pipeline';
import type { AccountInstance, FileInstance, FilePublicJson, ProjectInstance } from '../../infrastructure/database/models';

/**
 * Uploaded file lifecycle.
 *
 * An upload returns as soon as the record exists; the pipeline then runs on a
 * worker thread and the record's status carries progress. Holding the HTTP
 * request open for the duration would tie up a connection for as long as the
 * provider takes, which on a large file is minutes.
 */

/**
 * Lists a project's files.
 *
 * @param {string} projectId Project identifier.
 * @returns {Promise<Array<object>>} Client safe files.
 */
async function listFiles(projectId: string | number): Promise<FilePublicJson[]> {
  const files = await File.findAll({
    where: { projectId },
    order: [['created_at', 'DESC']],
  });
  return files.map((file) => file.toPublicJson());
}

/**
 * Creates a file from a document and starts processing it.
 *
 * The document arrives as JSON text under a name that has already been
 * sanitised, rather than as a multer descriptor, because a file does not only
 * ever come from an upload. Somebody can also describe one in a sentence, and
 * that is a file by every measure that matters here: it has a name, a source
 * language, targets and keys. Keeping one creation path means the duplicate
 * name check, the archive, the record and the pipeline cannot differ between
 * the two, and validating bytes stays with whichever caller is holding them.
 *
 * @param {object} params Upload parameters.
 * @param {object} params.project Owning project.
 * @param {object} params.namespace Namespace owning the project.
 * @param {object} params.actor Account creating the file.
 * @param {string} params.content Locale document as JSON text.
 * @param {string} params.filename Sanitised filename to store it under.
 * @param {string} params.sourceLang Locale of the document.
 * @param {string[]} params.targetLangs Requested target locales.
 * @returns {Promise<{file: FileInstance, processing: Promise<void>}>}
 * @throws {ConflictError} When the project already has a file with that name.
 */
async function createUpload({
  project,
  namespace,
  actor,
  content,
  filename,
  sourceLang,
  targetLangs,
}: { project: ProjectInstance; namespace: AccountInstance; actor: AccountInstance; content: string; filename: string; sourceLang?: string; targetLangs?: readonly string[]; }): Promise<{ file: FileInstance; processing: Promise<void>; }> {
  const normalizedSource = assertLangCode(sourceLang ?? MASTER_LANG_CODE);
  const normalizedTargets = [...new Set((targetLangs ?? []).map(assertLangCode))].filter(
    (code) => code !== normalizedSource,
  );

  if (normalizedTargets.length === 0) {
    throw new BadRequestError('Select at least one target language that differs from the source.');
  }

  const duplicate = await File.findOne({
    where: { projectId: project.id, filename },
  });
  if (duplicate !== null) {
    throw new ConflictError('This project already has a file with that name.');
  }

  const record = await File.create({
    projectId: project.id,
    filename,
    sourceLangCode: normalizedSource,
    targetLangCodes: normalizedTargets,
    status: 'PENDING',
  });

  // The archive holds the validated document rather than the exact bytes that
  // arrived, which differ only by a byte order mark. Nothing reads it back, the
  // master is rebuilt from the database, and this way an archived file is
  // always parseable whichever route created it.
  //
  // Written after the row rather than before it, so the copy can be named for
  // the row and found again when the row is deleted.
  const buffer = Buffer.from(content, 'utf8');
  await persistRawUpload(project.id, record.id, buffer);

  logger.info('File created.', {
    fileId: record.id,
    projectId: project.id,
    bytes: buffer.length,
  });

  // Started but not awaited: the response returns immediately and the client
  // polls the file's status.
  const processing = processFile({ file: record, project, namespace, actor, content });

  return { file: record, processing };
}

/**
 * Rebuilds the English master document from what is stored.
 *
 * A rerun must not depend on the original upload still being on disk, and the
 * stored master is the authoritative text anyway: it carries every correction
 * made in the editor since the upload.
 *
 * @param {string} fileId File identifier.
 * @returns {Promise<{content: string, keyNames: string[]}>} Master document and
 *   the key names it contains.
 */
async function buildMasterDocument(fileId: string): Promise<{ content: string; keyNames: string[]; }> {
  const keys = await TranslationKey.findAll({
    where: { fileId },
    attributes: ['keyName', 'originalText'],
    order: [['key_name', 'ASC']],
  });

  return {
    content: JSON.stringify(Object.fromEntries(keys.map((key) => [key.keyName, key.originalText]))),
    keyNames: keys.map((key) => key.keyName),
  };
}

/**
 * Adds target locales to a file and translates the existing keys into them.
 *
 * Only the new locales are produced. The ones already present are not
 * retranslated, so adding a language never disturbs work already reviewed, and
 * costs provider quota for the new language alone.
 *
 * @param {object} params Parameters.
 * @param {object} params.file File model instance.
 * @param {object} params.project Owning project.
 * @param {string[]} params.targetLangs Locales to add.
 * @returns {Promise<{file: FileInstance, added: string[], processing: Promise<void>}>}
 * @throws {BadRequestError} When no locale would be added or the file is empty.
 */
async function addTargetLanguages({ file, project, namespace, actor, targetLangs }: { file: FileInstance; project: ProjectInstance; namespace: AccountInstance; actor: AccountInstance; targetLangs: string[]; }): Promise<{ file: FileInstance; added: string[]; processing: Promise<void>; }> {
  const normalized = [...new Set(targetLangs.map(assertLangCode))];
  const existing = new Set([...file.targetLangCodes, file.sourceLangCode, MASTER_LANG_CODE]);
  const added = normalized.filter((code) => !existing.has(code));

  if (added.length === 0) {
    throw new BadRequestError('Every language listed is already on this file.');
  }

  const { content, keyNames } = await buildMasterDocument(file.id);
  if (keyNames.length === 0) {
    throw new BadRequestError('This file has no keys to translate yet.');
  }

  await file.update({ targetLangCodes: [...file.targetLangCodes, ...added] });

  logger.info('Languages added to file.', { fileId: file.id, added });

  // The document is rebuilt from the English master, so the source is English
  // whatever the file was originally uploaded in.
  const processing = processFile({
    file,
    project,
    namespace,
    actor,
    content,
    sourceLang: MASTER_LANG_CODE,
    targetLangs: added,
  });

  return { file, added, processing };
}

/**
 * Retranslates named keys only, leaving every other key untouched.
 *
 * The whole file rerun already exists and is the wrong tool for a corrected
 * string: it sends every key to a provider to refresh one of them, which on a
 * file of a few thousand strings is thousands of strings of quota to fix a
 * typo. This takes the identifiers the caller names, rebuilds a document from
 * just those masters, and runs the pipeline over that.
 *
 * The rest of the file is not merely unchanged, it is never sent: the worker
 * receives the selected keys and nothing else.
 *
 * @param {object} params Parameters.
 * @param {object} params.file File model instance.
 * @param {object} params.project Owning project.
 * @param {string[]} params.keyIds Translation key identifiers to refresh.
 * @param {string[]} [params.targetLangs] Locales to produce. Defaults to the
 *   file's own target locales.
 * @returns {Promise<{file: FileInstance, keys: object[], targetLangs: string[], processing: Promise<void>}>}
 * @throws {NotFoundError} When an identifier does not belong to this file.
 * @throws {BadRequestError} When no locale would be produced.
 */
async function retranslateKeys({ file, project, namespace, actor, keyIds, targetLangs }: { file: FileInstance; project: ProjectInstance; namespace: AccountInstance; actor: AccountInstance; keyIds: string[]; targetLangs?: string[]; }): Promise<{ file: FileInstance; keys: Array<{ id: string; key_name: string; }>; targetLangs: string[]; processing: Promise<void>; }> {
  const wanted = [...new Set(keyIds)];

  // The file predicate is what stops a caller from refreshing, and so
  // rewriting, a key in another namespace's project by naming its identifier.
  const keys = await TranslationKey.findAll({
    where: { id: wanted, fileId: file.id },
    attributes: ['id', 'keyName', 'originalText'],
    order: [['key_name', 'ASC']],
  });

  if (keys.length !== wanted.length) {
    throw new NotFoundError('Every key must belong to this file.');
  }

  const fileLocales = new Set(file.targetLangCodes);
  const requested =
    targetLangs === undefined
      ? [...fileLocales]
      : [...new Set(targetLangs.map(assertLangCode))].filter((code) => fileLocales.has(code));

  if (requested.length === 0) {
    throw new BadRequestError(
      targetLangs === undefined
        ? 'This file has no target languages to refresh.'
        : 'None of those languages are on this file.',
    );
  }

  logger.info('Retranslating selected keys.', {
    fileId: file.id,
    keyCount: keys.length,
    targetLangs: requested,
  });

  // The document is rebuilt from the stored English master, so the source is
  // English whatever the file was originally uploaded in.
  const content = JSON.stringify(
    Object.fromEntries(keys.map((key) => [key.keyName, key.originalText])),
  );

  const processing = processFile({
    file,
    project,
    namespace,
    actor,
    content,
    sourceLang: MASTER_LANG_CODE,
    targetLangs: requested,
  });

  return {
    file,
    keys: keys.map((key) => ({ id: key.id, key_name: key.keyName })),
    targetLangs: requested,
    processing,
  };
}

/**
 * Merges a dropped document into a file, adding only keys it does not have.
 *
 * An existing key is left exactly as it is: its master text, its translations
 * and any manual correction all survive. Only names absent from the file are
 * translated, into every locale the file already carries.
 *
 * The document arrives as JSON text rather than as an upload, because it does
 * not always arrive as a file. An upload hands over what was dropped on the
 * editor; the assistant hands over keys somebody typed into a sentence. Both
 * are the same document by the time they reach here, and validating the bytes
 * belongs to whichever caller is holding them.
 *
 * Text rather than a parsed object, because that is what the pipeline takes:
 * parsing is worker thread work, and handing it an object here would only mean
 * serialising it again on the way.
 *
 * @param {object} params Parameters.
 * @param {object} params.file File model instance.
 * @param {object} params.project Owning project.
 * @param {object} params.namespace Namespace owning the project.
 * @param {object} params.actor Account performing the merge.
 * @param {string} params.content Locale document as JSON text.
 * @returns {Promise<{file: FileInstance, existingKeyCount: number, processing: Promise<void>}>}
 */
async function mergeKeys({ file, project, namespace, actor, content }: { file: FileInstance; project: ProjectInstance; namespace: AccountInstance; actor: AccountInstance; content: string; }): Promise<{ file: FileInstance; existingKeyCount: number; processing: Promise<void>; }> {
  const { keyNames } = await buildMasterDocument(file.id);

  logger.info('Merging keys into file.', {
    fileId: file.id,
    existingKeyCount: keyNames.length,
  });

  /*
   * The document is handed to the worker whole, together with the names already
   * held, rather than being diffed here. Parsing and flattening are pipeline
   * work and belong off the main thread; doing the comparison there also means
   * one parse rather than two.
   */
  const processing = processFile({
    file,
    project,
    namespace,
    actor,
    content,
    skipKeyNames: keyNames,
  });

  return { file, existingKeyCount: keyNames.length, processing };
}

/**
 * Deletes a file and everything under it.
 *
 * @param {string} projectId Owning project.
 * @param {string} fileId File identifier.
 * @returns {Promise<void>}
 * @throws {NotFoundError} When the file does not belong to the project.
 */
async function deleteFile(projectId: string | number, fileId: string): Promise<void> {
  const deleted = await File.destroy({ where: { id: fileId, projectId } });
  if (deleted === 0) {
    throw new NotFoundError('That file does not exist on this project.');
  }

  // The row is gone, so nothing can reach the archived copy any more. Removing
  // it here is what stops the storage directory growing without bound.
  await removeRawUpload(projectId, fileId);

  logger.info('File deleted.', { fileId, projectId });
}

export {
  listFiles,
  createUpload,
  addTargetLanguages,
  retranslateKeys,
  mergeKeys,
  buildMasterDocument,
  deleteFile,
};
