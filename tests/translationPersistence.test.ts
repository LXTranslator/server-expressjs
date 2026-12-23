import { setupTestApp, teardownTestApp, registerAccount, createProject } from './helpers/testApp';
import { sequelize, File, Translation, TranslationKey } from '../src/infrastructure/database/models';
import { computeTextHash } from '../src/core/textHash';
import { persistPipelineResult } from '../src/modules/files/file.pipeline';
import type { FileInstance } from '../src/infrastructure/database/models';
import type { PipelineResult } from '../src/workers/pipeline';

/*
 * Saving what a pipeline run produced.
 *
 * Rows are written in batches, so these pin what a row by row write gave for
 * free: a correction survives, a repeated name does not collide, and a file
 * larger than one batch arrives whole.
 */

describe('saving a pipeline result', () => {
  let projectId: number;
  let file: FileInstance;

  beforeAll(async () => {
    const app = await setupTestApp();
    const { token, account } = await registerAccount(app);
    projectId = (await createProject(app, token, account.user_id)).id;
  });

  afterAll(teardownTestApp);

  beforeEach(async () => {
    file = await File.create({
      projectId,
      filename: `${Math.random().toString(36).slice(2)}.json`,
      sourceLangCode: 'en_us',
      targetLangCodes: ['th_th', 'ja_jp'],
      status: 'PROCESSING',
    });
  });

  /** Builds a run over the given `[name, master text]` pairs. */
  function run(entries: Array<[string, string]>, suffix = ''): PipelineResult {
    return {
      sourceLang: 'en_us',
      masterLang: 'en_us',
      keys: entries.map(([keyName, text]) => ({
        keyName,
        originalText: text,
        sourceText: null,
        textHash: computeTextHash(text),
      })),
      translations: Object.fromEntries(
        ['th_th', 'ja_jp'].map((langCode) => [
          langCode,
          entries.map(([keyName, text]) => ({
            keyName,
            langCode,
            translatedText: `${langCode} ${text}${suffix}`,
            sourceHash: computeTextHash(text),
          })),
        ]),
      ),
      keyCount: entries.length,
      skippedKeyCount: 0,
    };
  }

  /** Reads one stored translation. */
  async function stored(keyName: string, langCode: string) {
    const key = await TranslationKey.findOne({ where: { fileId: file.id, keyName }, rejectOnEmpty: true });
    return Translation.findOne({ where: { translationKeyId: key.id, langCode }, rejectOnEmpty: true });
  }

  it('keeps a correction on a rerun and refreshes the rest', async () => {
    await persistPipelineResult(file, run([['a', 'One'], ['b', 'Two']]));
    await (await stored('a', 'th_th')).update({ translatedText: 'reviewed', isManual: true });

    await persistPipelineResult(file, run([['a', 'One'], ['b', 'Two']], ' again'));

    expect(await stored('a', 'th_th')).toMatchObject({ translatedText: 'reviewed', isManual: true });
    expect(await stored('a', 'ja_jp')).toMatchObject({ translatedText: 'ja_jp One again' });
    expect(await stored('b', 'th_th')).toMatchObject({ translatedText: 'th_th Two again' });
  });

  it('replaces a correction once its master text has changed', async () => {
    await persistPipelineResult(file, run([['a', 'One']]));
    await (await stored('a', 'th_th')).update({ translatedText: 'reviewed', isManual: true });

    await persistPipelineResult(file, run([['a', 'Changed']]));

    expect(await stored('a', 'th_th')).toMatchObject({ translatedText: 'th_th Changed', isManual: false });
  });

  it('keeps the last spelling when a document names one path twice', async () => {
    await persistPipelineResult(file, run([['a.b', 'First'], ['a.b', 'Second']]));

    expect(file.keyCount).toBe(1);
    expect(await stored('a.b', 'th_th')).toMatchObject({ translatedText: 'th_th Second' });
  });

  it('saves nothing when a key is invalid', async () => {
    const result = run([['a', 'One'], ['b', 'Two']]);
    result.keys[1].textHash = 'not a fingerprint';

    await expect(persistPipelineResult(file, result)).rejects.toThrow();
    expect(await TranslationKey.count({ where: { fileId: file.id } })).toBe(0);
  });

  it('saves a file larger than one batch without a statement per row', async () => {
    const entries = Array.from({ length: 1001 }, (_, n): [string, string] => [`key_${n}`, `Text ${n}`]);
    const query = jest.spyOn(sequelize, 'query');
    await persistPipelineResult(file, run(entries));
    const statements = query.mock.calls.length;
    query.mockRestore();

    expect(statements).toBeLessThan(30);
    expect(file.keyCount).toBe(1001);
    expect(await Translation.count({
      include: [{ model: TranslationKey, as: 'translationKey', where: { fileId: file.id } }],
    })).toBe(2002);
  });
});
