import crypto from 'node:crypto';
import { Op } from 'sequelize';
import config from '../../config';
import { MfaChallenge } from '../../infrastructure/database/models';
import { UnauthorizedError } from '../../core/errors';
import { hashToken } from './token.service';
import type { AccountInstance, MfaChallengeInstance } from '../../infrastructure/database/models';

/**
 * The login challenge that sits between a correct password and a session.
 *
 * It is spent with a conditional UPDATE rather than a read followed by a write,
 * so two concurrent requests cannot both win.
 */

/** Bytes behind a login challenge string. */
const CHALLENGE_BYTES = 32;

/** Guesses allowed against one challenge before it is spent. */
const MAX_CHALLENGE_ATTEMPTS = 5;

/**
 * Mints a login challenge for an account that has proved its password.
 *
 * @param {object} account Account whose first factor is satisfied.
 * @returns {Promise<{challengeToken: string, expiresIn: number}>}
 */
async function issueChallenge(account: AccountInstance): Promise<{ challengeToken: string; expiresIn: number; }> {
  const challengeToken = crypto.randomBytes(CHALLENGE_BYTES).toString('base64url');
  const expiresIn = config.security.shortLivedTokenTtlSeconds;

  await MfaChallenge.create({
    accountId: account.id,
    tokenHash: hashToken(challengeToken),
    expiresAt: new Date(Date.now() + expiresIn * 1000),
  });

  return { challengeToken, expiresIn };
}

/**
 * Loads a live challenge by the string presented.
 *
 * @param {string} challengeToken Raw challenge string.
 * @returns {Promise<object>} The challenge row.
 * @throws {UnauthorizedError} When it cannot be redeemed.
 */
async function loadChallenge(challengeToken: string): Promise<MfaChallengeInstance> {
  if (typeof challengeToken !== 'string' || challengeToken.length === 0) {
    throw new UnauthorizedError('That sign in attempt is invalid or has expired.');
  }

  const record = await MfaChallenge.findOne({
    where: {
      tokenHash: hashToken(challengeToken),
      consumedAt: null,
      expiresAt: { [Op.gt]: new Date() },
    },
  });

  if (record === null) {
    throw new UnauthorizedError('That sign in attempt is invalid or has expired.');
  }
  if (record.attempts >= MAX_CHALLENGE_ATTEMPTS) {
    throw new UnauthorizedError('That sign in attempt is invalid or has expired.');
  }

  return record;
}

/**
 * Marks a challenge spent, atomically.
 *
 * @param {object} challenge Challenge row.
 * @returns {Promise<boolean>} True when this caller was the one that spent it.
 */
async function consumeChallenge(challenge: MfaChallengeInstance): Promise<boolean> {
  const [updated] = await MfaChallenge.update(
    { consumedAt: new Date() },
    { where: { id: challenge.id, consumedAt: null } },
  );
  return updated === 1;
}

/**
 * Records one wrong code against a challenge.
 *
 * @param {object} challenge Challenge row.
 * @returns {Promise<void>}
 */
async function registerChallengeAttempt(challenge: MfaChallengeInstance): Promise<void> {
  await challenge.increment('attempts');
}

/**
 * Drops every outstanding challenge for an account.
 *
 * Called when the account locks, so a challenge minted just before the lock
 * cannot be carried through it.
 *
 * @param {string} accountId Account identifier.
 * @returns {Promise<void>}
 */
async function revokeChallenges(accountId: string): Promise<void> {
  await MfaChallenge.update(
    { consumedAt: new Date() },
    { where: { accountId, consumedAt: null } },
  );
}

/**
 * Deletes challenges that are spent or long expired.
 *
 * @returns {Promise<number>} Rows removed.
 */
async function purgeExpiredChallenges(): Promise<number> {
  return MfaChallenge.destroy({
    where: { expiresAt: { [Op.lt]: new Date() } },
  });
}

export {
  MAX_CHALLENGE_ATTEMPTS,
  issueChallenge,
  loadChallenge,
  consumeChallenge,
  registerChallengeAttempt,
  revokeChallenges,
  purgeExpiredChallenges,
};
