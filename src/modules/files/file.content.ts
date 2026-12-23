import { BadRequestError } from '../../core/errors';

/**
 * Checks on what a caller hands over as a locale file: its bytes and the
 * locale codes that go with it. Pure, so a schema and a service can share them.
 */

/**
 * Locale codes accepted for source and target languages.
 *
 * Two to eight lowercase letters, optionally followed by an underscore and a
 * two to eight character region or script subtag.
 *
 * The language part is not two letters. Plenty of locales worth translating
 * into have no two letter code at all, and a stricter rule would silently put
 * them out of reach: `bar` for Bavarian, `nds_de` for Low German, `zlm_arab`
 * for Malay in Jawi script, `sah_sah` for Yakut. What the pattern still
 * guarantees is the only thing it is here to guarantee, that the value is safe
 * to place in a generated filename.
 */
const LANG_CODE_PATTERN = /^[a-z]{2,8}(_[a-z0-9]{2,8})?$/;

/**
 * Validates a locale code.
 *
 * The value reaches a generated filename, so it is checked against a strict
 * pattern rather than trusted.
 *
 * @param {string} code Candidate locale code.
 * @returns {string} The normalised code.
 * @throws {BadRequestError} When the code is malformed.
 */
function assertLangCode(code: string): string {
  const normalized = String(code).trim().toLowerCase();
  if (!LANG_CODE_PATTERN.test(normalized)) {
    throw new BadRequestError(
      `"${code}" is not a valid locale code. Use a form such as en_us, th_th or nds_de.`,
    );
  }
  return normalized;
}

/**
 * Verifies that uploaded bytes really are a JSON object.
 *
 * The extension and content type are both client controlled, so this is the
 * only check that actually proves what the file is.
 *
 * @param {Buffer} buffer Uploaded bytes.
 * @returns {string} The verified UTF-8 text.
 * @throws {BadRequestError} When the content is not a JSON object.
 */
function assertJsonObject(buffer: Buffer): string {
  const text = buffer.toString('utf8');

  // A byte order mark is legal in a text file but breaks JSON.parse.
  const withoutBom = text.charCodeAt(0) === 0xfeff ? text.slice(1) : text;

  let parsed;
  try {
    parsed = JSON.parse(withoutBom);
  } catch (error) {
    throw new BadRequestError(`The file is not valid JSON: ${(error as Error).message}`);
  }

  if (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) {
    throw new BadRequestError('The translation file must contain a JSON object at its root.');
  }

  return withoutBom;
}

export { LANG_CODE_PATTERN, assertLangCode, assertJsonObject };
