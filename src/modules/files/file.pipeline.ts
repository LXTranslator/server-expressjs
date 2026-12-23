import logger from '../../core/logger';
import { sequelize, TranslationKey, Translation } from '../../infrastructure/database/models';
import { translationPool } from '../../workers/pool';
import * as accountKeyService from '../accountKeys/accountKey.service';
import type { AccountInstance, FileInstance, ProjectInstance } from '../../infrastructure/database/models';
import type { PipelineResult } from '../../workers/pipeline';
import type { TranslationJobError } from '../../workers/pool';

/**
 * One pipeline run for one file: the job, its result in the database, and the
 * file status that reports the outcome.
 */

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
    const existingKeys = await TranslationKey.findAll({
      where: { fileId: file.id },
      transaction,
    });
    const keysByName = new Map(existingKeys.map((key) => [key.keyName, key]));

    for (const incoming of result.keys) {
      let key = keysByName.get(incoming.keyName);

      if (key === undefined) {
        key = await TranslationKey.create(
          {
            fileId: file.id,
            keyName: incoming.keyName,
            originalText: incoming.originalText,
            sourceText: incoming.sourceText,
            textHash: incoming.textHash,
          },
          { transaction },
        );
      } else {
        await key.update(
          {
            originalText: incoming.originalText,
            sourceText: incoming.sourceText,
            textHash: incoming.textHash,
          },
          { transaction },
        );
      }
      keysByName.set(incoming.keyName, key);
    }

    for (const [langCode, rows] of Object.entries(result.translations)) {
      for (const row of rows) {
        const key = keysByName.get(row.keyName);
        if (key === undefined) continue;

        const existing = await Translation.findOne({
          where: { translationKeyId: key.id, langCode },
          transaction,
        });

        if (existing === null) {
          await Translation.create(
            {
              translationKeyId: key.id,
              langCode,
              translatedText: row.translatedText,
              sourceHash: row.sourceHash,
              isManual: false,
            },
            { transaction },
          );
          continue;
        }

        // A human correction outranks a machine rerun, unless the source text
        // itself changed, in which case the correction is already stale.
        const sourceChanged = existing.sourceHash !== row.sourceHash;
        if (existing.isManual && !sourceChanged) continue;

        await existing.update(
          {
            translatedText: row.translatedText,
            sourceHash: row.sourceHash,
            isManual: false,
          },
          { transaction },
        );
      }
    }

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

export { processFile };
