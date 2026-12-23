import logger from '../../core/logger';
import { sequelize, TranslationKey, Translation } from '../../infrastructure/database/models';
import { translationPool } from '../../workers/pool';
import * as accountKeyService from '../accountKeys/accountKey.service';
import type { CreationAttributes, Transaction } from 'sequelize';
import type { AccountInstance, FileInstance, ProjectInstance, TranslationInstance, TranslationKeyInstance } from '../../infrastructure/database/models';
import type { PipelineResult } from '../../workers/pipeline';
import type { TranslationJobError } from '../../workers/pool';

/**
 * One pipeline run for one file: the job, its result in the database, and the
 * file status that reports the outcome.
 */

/** Rows per statement, so one large file cannot build an unbounded query. */
const BATCH_SIZE = 500;

/**
 * Splits rows into batches of {@link BATCH_SIZE}.
 *
 * @param {T[]} rows Rows to split.
 * @returns {T[][]} The batches, in order.
 */
function inBatches<T>(rows: T[]): T[][] {
  const batches: T[][] = [];
  for (let start = 0; start < rows.length; start += BATCH_SIZE) {
    batches.push(rows.slice(start, start + BATCH_SIZE));
  }
  return batches;
}

/**
 * Writes the master text of every key a run produced.
 *
 * @param {string} fileId File the keys belong to.
 * @param {object[]} incoming Keys from the pipeline.
 * @param {Transaction} transaction Transaction to write in.
 * @returns {Promise<{keysByName: Map<string, TranslationKeyInstance>, heldKeyIds: string[]}>}
 *   The file's keys, and which of the run's keys it already held.
 */
async function saveKeys(fileId: string, incoming: PipelineResult['keys'], transaction: Transaction): Promise<{ keysByName: Map<string, TranslationKeyInstance>; heldKeyIds: string[]; }> {
  const held = await TranslationKey.findAll({ where: { fileId }, transaction });
  const keysByName = new Map(held.map((key) => [key.keyName, key]));

  // A document can spell one path twice, as `{"a.b": …}` and `{"a": {"b": …}}`.
  // The last spelling wins, and a batch insert must see the name only once.
  const latest = new Map(incoming.map((key) => [key.keyName, key]));

  const heldKeyIds: string[] = [];
  const added: Array<CreationAttributes<TranslationKeyInstance>> = [];
  for (const { keyName, originalText, sourceText, textHash } of latest.values()) {
    const key = keysByName.get(keyName);
    if (key === undefined) {
      added.push({ fileId, keyName, originalText, sourceText, textHash });
    } else {
      heldKeyIds.push(key.id);
      await key.update({ originalText, sourceText, textHash }, { transaction });
    }
  }

  for (const batch of inBatches(added)) {
    // A batch insert skips the model's validators unless it is asked not to.
    const created = await TranslationKey.bulkCreate(batch, { transaction, validate: true });
    for (const key of created) keysByName.set(key.keyName, key);
  }

  return { keysByName, heldKeyIds };
}

/**
 * Writes every translation a run produced.
 *
 * @param {object} translations Rows from the pipeline, by locale.
 * @param {object} keys What {@link saveKeys} returned.
 * @param {Transaction} transaction Transaction to write in.
 * @returns {Promise<void>}
 */
async function saveTranslations(
  translations: PipelineResult['translations'],
  { keysByName, heldKeyIds }: Awaited<ReturnType<typeof saveKeys>>,
  transaction: Transaction,
): Promise<void> {
  const langCodes = Object.keys(translations);

  // Only a key the file already held can have a translation. The rows are locked
  // because an editor may correct one between this read and the write below.
  const held = new Map<string, TranslationInstance>();
  for (const batch of inBatches(heldKeyIds)) {
    const rows = await Translation.findAll({
      where: { translationKeyId: batch, langCode: langCodes },
      lock: transaction.LOCK.UPDATE,
      transaction,
    });
    for (const row of rows) held.set(`${row.langCode}:${row.translationKeyId}`, row);
  }

  const added: Array<CreationAttributes<TranslationInstance>> = [];
  for (const [langCode, rows] of Object.entries(translations)) {
    const latest = new Map(rows.map((row) => [row.keyName, row]));

    for (const { keyName, translatedText, sourceHash } of latest.values()) {
      const key = keysByName.get(keyName);
      if (key === undefined) continue;

      const existing = held.get(`${langCode}:${key.id}`);
      if (existing === undefined) {
        added.push({ translationKeyId: key.id, langCode, translatedText, sourceHash, isManual: false });
        continue;
      }

      // A human correction outranks a machine rerun, unless the source text
      // itself changed, in which case the correction is already stale.
      if (existing.isManual && existing.sourceHash === sourceHash) continue;

      await existing.update({ translatedText, sourceHash, isManual: false }, { transaction });
    }
  }

  for (const batch of inBatches(added)) {
    await Translation.bulkCreate(batch, { transaction, validate: true });
  }
}

/**
 * Persists pipeline output for a file inside one transaction.
 *
 * Manual edits are preserved: a translation a human has corrected is not
 * overwritten by a rerun.
 *
 * @param {object} file File model instance.
 * @param {object} result Pipeline output.
 * @returns {Promise<void>}
 */
async function persistPipelineResult(file: FileInstance, result: PipelineResult): Promise<void> {
  await sequelize.transaction(async (transaction) => {
    const keys = await saveKeys(file.id, result.keys, transaction);
    await saveTranslations(result.translations, keys, transaction);

    // Counted rather than taken from the result, because a merge run carries
    // only the keys it added and would otherwise reset the total to those.
    const keyCount = await TranslationKey.count({ where: { fileId: file.id }, transaction });

    await file.update(
      {
        status: 'READY',
        keyCount,
        errorMessage: null,
        processedAt: new Date(),
      },
      { transaction },
    );
  });
}

/**
 * Runs the pipeline for a file and records the outcome.
 *
 * Never rejects: the file's status is the channel through which failure is
 * reported, because the caller has usually already responded by this point.
 *
 * The credentials come from the namespace that owns the project and from the
 * person who asked, narrowed to the platform the project selected. A project
 * holds no keys of its own, so `actor` is not optional in spirit: without it
 * the chain has no personal tail to fall back to when the organization's keys
 * are spent.
 *
 * @param {object} params Processing parameters.
 * @param {object} params.file File model instance.
 * @param {object} params.project Owning project.
 * @param {object} params.namespace Namespace account owning the project.
 * @param {object} params.actor Account that asked for this work.
 * @param {string} params.content Verified file content.
 * @param {string} [params.sourceLang] Locale of `content`, when it is not the
 *   file's original upload language. A run rebuilt from stored master text is
 *   already English, and saying so is what stops it being translated to English
 *   a second time.
 * @param {string[]} [params.targetLangs] Locales to produce, when only some of
 *   the file's locales are wanted.
 * @param {string[]} [params.skipKeyNames] Keys already held, left untouched.
 * @returns {Promise<void>}
 */
async function processFile({
  file,
  project,
  namespace,
  actor,
  content,
  sourceLang,
  targetLangs,
  skipKeyNames,
}: { file: FileInstance; project: ProjectInstance; namespace: AccountInstance; actor: AccountInstance; content: string; sourceLang?: string; targetLangs?: string[]; skipKeyNames?: string[]; }): Promise<void> {
  try {
    await file.update({ status: 'PROCESSING', errorMessage: null });

    const keys = await accountKeyService.loadDecryptedKeys({
      namespace,
      actor,
      provider: project.aiProvider,
    });

    const { result, attempts } = await translationPool.run({
      content,
      sourceLang: sourceLang ?? file.sourceLangCode,
      targetLangs: targetLangs ?? file.targetLangCodes,
      provider: project.aiProvider,
      model: project.aiModel,
      keys,
      skipKeyNames,
    });

    await persistPipelineResult(file, result);
    await accountKeyService.recordKeyAttempts(attempts);

    logger.info('File processed.', {
      fileId: file.id,
      keyCount: result.keys.length,
      skippedKeyCount: result.skippedKeyCount ?? 0,
    });
  } catch (error) {
    logger.error('File processing failed.', {
      fileId: file.id,
      message: (error as Error).message,
      kind: (error as Partial<TranslationJobError>).kind ?? null,
    });

    await accountKeyService.recordKeyAttempts((error as Partial<TranslationJobError>).attempts ?? []);

    // The stored message is already client safe: it originates either from the
    // application's own error taxonomy or from the provider error categories.
    await file
      .update({ status: 'FAILED', errorMessage: String((error as Error).message).slice(0, 500) })
      .catch(() => {});
  }
}

export { processFile, persistPipelineResult };
