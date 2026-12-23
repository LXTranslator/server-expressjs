import crypto from 'node:crypto';
import bcrypt from 'bcryptjs';
import { Op } from 'sequelize';
import config from '../../config';
import logger from '../../core/logger';
import { Account } from '../../infrastructure/database/models';
import { sendPasswordResetEmail } from '../../infrastructure/email/mailer';
import { ConflictError, UnauthorizedError } from '../../core/errors';
import { isReservedIdentifier } from '../../core/reservedIdentifiers';
import * as sessionService from './session.service';
import * as mfaService from './mfa.service';
import * as mfaChallengeService from './mfaChallenge.service';
import {
  issueAccessToken,
  issueActionToken,
  consumeActionToken,
  revokeActionTokens,
} from './token.service';
import type { AccountAttributes, AccountInstance } from '../../infrastructure/database/models';

/** Where a sign in came from, recorded on the session it starts. */
interface SignInContext {
  userAgent?: string;
  name?: string;
}

/** A sign in that started a session. */
interface SessionStarted {
  mfaRequired: false;
  account: AccountInstance;
  token: string;
  expiresIn: number;
}

/** A sign in that still needs the second factor. */
interface MfaChallenged {
  mfaRequired: true;
  challengeToken: string;
  expiresIn: number;
}

/** What a sign in answers: a session, or a demand for the second factor. */
type SignInResult = SessionStarted | MfaChallenged;

/**
 * Authentication logic.
 *
 * Design rules that recur throughout:
 *
 *   - Login and password reset never reveal whether an identifier exists.
 *     Registration does, because the product requires an availability check,
 *     and that endpoint is rate limited hard to compensate.
 *   - Passwords are stored as bcrypt digests and compared with bcrypt, so a
 *     database leak does not yield credentials.
 *   - Repeated failures lock an account for a cooling off period, which is what
 *     makes online guessing impractical.
 */

/**
 * A real bcrypt digest of a random value, computed once.
 *
 * When login is attempted against an address that has no account, the password
 * is still compared against this digest. That keeps the work done on a miss
 * comparable to the work done on a hit, so response timing does not reveal
 * which accounts exist. A hand written string would not work here: bcrypt
 * rejects a malformed digest immediately and the timing signal would remain.
 */
const TIMING_DECOY_HASH = bcrypt.hashSync(
  crypto.randomBytes(24).toString('hex'),
  config.security.bcryptRounds,
);

/**
 * Reports whether a user id or email is already taken.
 *
 * @param {{userId?: string, email?: string}} candidate Identifiers to check.
 * @returns {Promise<{user_id_available?: boolean, email_available?: boolean}>}
 */
async function checkAvailability({ userId, email }: { userId?: string; email?: string; }): Promise<{ user_id_available?: boolean; email_available?: boolean; }> {
  const result: { user_id_available?: boolean; email_available?: boolean; } = {};

  if (userId !== undefined) {
    // A reserved identifier is well formed but can never be claimed, so it is
    // reported the same way a taken one is.
    if (isReservedIdentifier(userId)) {
      result.user_id_available = false;
    } else {
      const existing = await Account.findOne({ where: { userId }, attributes: ['id'] });
      result.user_id_available = existing === null;
    }
  }

  if (email !== undefined) {
    const existing = await Account.findOne({ where: { email }, attributes: ['id'] });
    result.email_available = existing === null;
  }

  return result;
}

/**
 * Creates a personal account.
 *
 * The `type` column is fixed to USER here and is never read from the payload,
 * so nobody can register themselves an organization namespace directly.
 *
 * @param {{user_id: string, email: string, password: string}} input Validated payload.
 * @returns {Promise<{account: AccountInstance, token: string, expiresIn: number}>}
 * @throws {ConflictError} When the user id or email is taken.
 */
async function register(input: { user_id: string; email: string; password: string; }, context = {}): Promise<{ account: AccountInstance; token: string; expiresIn: number; }> {
  const existing = await Account.findOne({
    where: { [Op.or]: [{ userId: input.user_id }, { email: input.email }] },
  });

  if (existing !== null) {
    const field = existing.userId === input.user_id ? 'user id' : 'email address';
    throw new ConflictError(`That ${field} is already registered.`);
  }

  const passwordHash = await bcrypt.hash(input.password, config.security.bcryptRounds);

  const account = await Account.create({
    userId: input.user_id,
    email: input.email,
    passwordHash,
    type: 'USER',
    displayName: input.user_id,
  });

  logger.info('Account registered.', { accountId: account.id, userId: account.userId });

  const { token, expiresIn } = await issueAccessToken(account, context);
  return { account, token, expiresIn };
}

/**
 * Refuses a sign in while the account sits inside its lockout window.
 *
 * @param {object} account Account record.
 * @returns {void}
 * @throws {UnauthorizedError} When the account is locked.
 */
function assertNotLocked(account: AccountInstance): void {
  if (account.lockedUntil !== null && account.lockedUntil > new Date()) {
    throw new UnauthorizedError(
      'This account is temporarily locked after too many failed attempts. Try again later.',
    );
  }
}

/**
 * Records one failed credential attempt, locking the account at the ceiling.
 *
 * Every credential a sign in can fail on shares this counter. Giving a second
 * factor its own budget would hand somebody who already holds the password a
 * fresh set of guesses, which is the opposite of what the factor is for.
 *
 * @param {object} account Account record.
 * @returns {Promise<void>}
 */
async function registerFailedAttempt(account: AccountInstance): Promise<void> {
  const attempts = account.failedLoginAttempts + 1;
  const updates: Partial<Pick<AccountAttributes, 'failedLoginAttempts' | 'lockedUntil'>> = { failedLoginAttempts: attempts };

  if (attempts >= config.security.maxFailedLogins) {
    updates.lockedUntil = new Date(Date.now() + config.security.lockoutMinutes * 60 * 1000);
    updates.failedLoginAttempts = 0;
    logger.warn('Account locked after repeated failures.', { accountId: account.id });
  }

  await account.update(updates);
  logger.warn('Failed login attempt.', { accountId: account.id, attempts });
}

/**
 * Clears the failure counters, but only when there is something to clear.
 *
 * @param {object} account Account record.
 * @returns {Promise<void>}
 */
async function clearFailedAttempts(account: AccountInstance): Promise<void> {
  if (account.failedLoginAttempts !== 0 || account.lockedUntil !== null) {
    await account.update({ failedLoginAttempts: 0, lockedUntil: null });
  }
}

/**
 * The one gate every sign in passes through, whatever proved the identity.
 *
 * Password and provider sign ins converge here rather than each calling
 * `issueAccessToken` for themselves. That is deliberate and structural: the
 * moment a second sign in path mints its own session, every rule this function
 * enforces has to be remembered a second time, and the one that gets forgotten
 * is the one that is not yet written. A caller has proved *who* somebody is;
 * this decides whether that is enough to start a session.
 *
 * @param {object} account Account whose identity has already been proved.
 * @param {{userAgent?: string, name?: string}} [context] Recorded on the session.
 * @returns {Promise<{mfaRequired: false, account: AccountInstance, token: string, expiresIn: number}
 *   |{mfaRequired: true, challengeToken: string, expiresIn: number}>}
 * @throws {UnauthorizedError} When the account is locked.
 */
async function completeSignIn(account: AccountInstance, context: { userAgent?: string; name?: string; } = {}): Promise<SignInResult> {
  assertNotLocked(account);

  if (await mfaService.isEnabled(account.id)) {
    // The failure counters are deliberately left alone here. Clearing them on
    // a correct password would hand somebody who has the password an unlimited
    // supply of fresh attempts at the second factor, one reset per sign in.
    const { challengeToken, expiresIn } = await mfaChallengeService.issueChallenge(account);
    logger.info('Second factor required.', { accountId: account.id });
    return { mfaRequired: true, challengeToken, expiresIn };
  }

  await clearFailedAttempts(account);

  logger.info('Login succeeded.', { accountId: account.id });

  const { token, expiresIn } = await issueAccessToken(account, context);
  return { mfaRequired: false, account, token, expiresIn };
}

/**
 * Answers a login challenge and, if the code holds, starts the session.
 *
 * Either kind of code is accepted on the same field: a person reaching for a
 * recovery code has already lost their authenticator and should not also have
 * to tell the server which sort of code they are holding. The two shapes cannot
 * be confused, so the service decides.
 *
 * @param {{challenge_token: string, code: string}} input Validated payload.
 * @param {{userAgent?: string, name?: string}} [context] Recorded on the session.
 * @returns {Promise<{account: AccountInstance, token: string, expiresIn: number}>}
 * @throws {UnauthorizedError} When the challenge or the code does not hold.
 */
async function completeMfaChallenge(input: { challenge_token: string; code: string; }, context: { userAgent?: string; name?: string; } = {}): Promise<{ account: AccountInstance; token: string; expiresIn: number; }> {
  const challenge = await mfaChallengeService.loadChallenge(input.challenge_token);

  const account = await Account.findByPk(challenge.accountId);
  if (account === null) {
    throw new UnauthorizedError('That sign in attempt is invalid or has expired.');
  }

  assertNotLocked(account);

  const accepted = await mfaService.verifyAnyCode(account.id, input.code);

  if (!accepted) {
    await mfaChallengeService.registerChallengeAttempt(challenge);

    // The same counter the password uses. A second factor with a budget of its
    // own would give an attacker holding the password a fresh set of guesses.
    await registerFailedAttempt(account);

    await account.reload();
    if (account.lockedUntil !== null) {
      // A challenge minted just before the lock must not survive it.
      await mfaChallengeService.revokeChallenges(account.id);
    }

    logger.warn('Second factor rejected.', { accountId: account.id });
    throw new UnauthorizedError('That code is not correct.');
  }

  // Spending the challenge is the last thing that can fail, and it is
  // conditional, so two requests racing one challenge yield one session.
  const spent = await mfaChallengeService.consumeChallenge(challenge);
  if (!spent) {
    throw new UnauthorizedError('That sign in attempt is invalid or has expired.');
  }

  await clearFailedAttempts(account);

  logger.info('Second factor accepted.', { accountId: account.id });

  const { token, expiresIn } = await issueAccessToken(account, context);
  return { account, token, expiresIn };
}

/**
 * Authenticates a set of credentials.
 *
 * @param {{identifier: string, password: string}} input Validated payload.
 * @param {{userAgent?: string, name?: string}} [context] Where the sign in came
 *   from, recorded on the session so it can be recognised in a list later.
 * @returns {Promise<{account: AccountInstance, token: string, expiresIn: number}>}
 * @throws {UnauthorizedError} When the credentials are wrong or the account is locked.
 */
async function login(input: { identifier: string; password: string; }, context: SignInContext = {}): Promise<SignInResult> {
  const identifier = input.identifier.trim().toLowerCase();

  const account = await Account.findOne({
    where: { [Op.or]: [{ userId: identifier }, { email: identifier }] },
  });

  // A single message for every failure mode, so the response cannot be used to
  // discover which accounts exist.
  const genericFailure = new UnauthorizedError('The credentials you entered are not correct.');

  if (account === null) {
    // Spend comparable time on a miss so response timing does not leak whether
    // the account exists.
    await bcrypt.compare(input.password, TIMING_DECOY_HASH);
    throw genericFailure;
  }

  // Checked before the comparison, so a locked account is told it is locked
  // rather than spending one of its own attempts on a correct password.
  assertNotLocked(account);

  const matches = await bcrypt.compare(input.password, account.passwordHash);

  if (!matches) {
    await registerFailedAttempt(account);
    throw genericFailure;
  }

  return completeSignIn(account, context);
}

/**
 * Starts the forgot password flow.
 *
 * The response is identical whether or not the address is registered, so this
 * endpoint cannot be used to test which email addresses have accounts.
 *
 * @param {{email: string}} input Validated payload.
 * @returns {Promise<{token: string|null}>} Token, returned only outside production.
 */
async function requestPasswordReset(input: { email: string; }): Promise<{ token: string | null; }> {
  const account = await Account.findOne({ where: { email: input.email } });

  if (account === null) {
    logger.info('Password reset requested for an unknown address.', {});
    return { token: null };
  }

  // Any earlier link is invalidated, so only the newest one can be redeemed.
  await revokeActionTokens(account.id, 'PASSWORD_RESET');

  const { token, expiresInSeconds } = await issueActionToken({
    account,
    purpose: 'PASSWORD_RESET',
  });

  await sendPasswordResetEmail({
    to: account.email,
    userId: account.userId,
    token,
    expiresInSeconds,
  });

  logger.info('Password reset email dispatched.', { accountId: account.id });

  // Returned outside production only, so local development and the automated
  // tests can complete the flow without reading an inbox.
  return { token: config.isProduction ? null : token };
}

/**
 * Completes the forgot password flow.
 *
 * @param {{token: string, password: string}} input Validated payload.
 * @returns {Promise<{account: AccountInstance}>}
 * @throws {UnauthorizedError} When the token is invalid, expired or already used.
 */
async function resetPassword(input: { token: string; password: string; }): Promise<{ account: AccountInstance; }> {
  const { accountId } = await consumeActionToken({
    token: input.token,
    purpose: 'PASSWORD_RESET',
  });

  const account = await Account.findByPk(accountId);
  if (account === null) {
    throw new UnauthorizedError('The link is invalid or has expired.');
  }

  const passwordHash = await bcrypt.hash(input.password, config.security.bcryptRounds);

  await account.update({
    passwordHash,
    // Moving this forward invalidates every other outstanding action token.
    credentialsChangedAt: new Date(),
    failedLoginAttempts: 0,
    lockedUntil: null,
  });

  await revokeActionTokens(account.id);

  // Every session too. Somebody resetting a password they may have lost
  // control of is asking for whoever else holds it to be signed out, and a
  // session that survived the reset would defeat the reset.
  await sessionService.revokeAll({ accountId: account.id });

  logger.info('Password reset completed.', { accountId: account.id });
  return { account };
}

export type { SignInContext, SignInResult, SessionStarted, MfaChallenged };
export {
  checkAvailability,
  register,
  login,
  completeSignIn,
  completeMfaChallenge,
  assertNotLocked,
  registerFailedAttempt,
  clearFailedAttempts,
  requestPasswordReset,
  resetPassword,
};
