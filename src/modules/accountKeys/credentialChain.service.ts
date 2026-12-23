import config from '../../config';
import logger from '../../core/logger';
import { AccountApiKey } from '../../infrastructure/database/models';
import { getProvider } from '../../infrastructure/ai/providers';
import { decryptSecret } from '../../infrastructure/crypto/secretBox';
import type { AccountInstance } from '../../infrastructure/database/models';
import type { KeyAttempt, KeyAttemptEvent, ProviderKey } from '../../infrastructure/ai/types';

/**
 * Decides which stored credential pays for a request, and in what order.
 *
 * Inside an organization the
 * organization's credentials are tried first and the member's personal
 * credentials come after them. A member never reaches another member's keys,
 * and the organization never reaches a personal key belonging to somebody who
 * is not making the request.
 */

/** Where a credential in the chain came from. */
type KeyOrigin = 'ORG' | 'USER' | 'BUILT_IN';

/** A decrypted credential in the chain, never sent to a client. */
interface DecryptedKey extends ProviderKey {
  accountId: string | null;
  origin: KeyOrigin;
  provider: string;
  chatModel: string;
  embeddingModel: string | null;
  label: string | null;
  lastFour: string | null;
}

/** A credential that names an embedding model. */
type EmbeddingKey = DecryptedKey & { embeddingModel: string };

/**
 * Loads and decrypts one account's credentials in priority order.
 *
 * @param {string} accountId Account identifier.
 * @param {string} origin Where the credential came from, recorded on each entry.
 * @returns {Promise<Array<object>>} Decrypted credentials.
 */
async function loadForAccount(accountId: string, origin: KeyOrigin): Promise<DecryptedKey[]> {
  const rows = await AccountApiKey.scope('withSecret').findAll({
    where: { accountId, isActive: true },
    order: [['priority_order', 'ASC'], ['created_at', 'ASC']],
  });

  const keys: DecryptedKey[] = [];
  for (const row of rows) {
    try {
      keys.push({
        id: row.id,
        accountId: row.accountId,
        origin,
        provider: row.provider,
        chatModel: row.chatModel,
        embeddingModel: row.embeddingModel,
        apiKey: decryptSecret(row.apiKey),
        label: row.label,
        lastFour: row.lastFour,
      });
    } catch (error) {
      // A key that cannot be decrypted is skipped rather than fatal, so one
      // corrupt row does not take the whole account offline.
      logger.error('A stored account API key could not be decrypted.', {
        accountId,
        keyId: row.id,
        message: (error as Error).message,
      });
    }
  }

  return keys;
}

/**
 * Names the platform an account can actually pay for, highest priority first.
 *
 * Used to choose the platform of a new project. Without it a project falls back
 * to the configured default, which is the offline mock, and an account that has
 * carefully added a real credential gets projects that translate to placeholder
 * text and report themselves as finished.
 *
 * Nothing is decrypted here. Choosing a default needs the name of a platform,
 * not the secret that pays for it, and the one function allowed to decrypt
 * should stay the one that is about to make a provider call.
 *
 * The organization is asked first and the person second, matching the order the
 * chain is walked, so a new project in an organization defaults to what the
 * organization pays for rather than to a member's personal vendor.
 *
 * @param {object} params Parameters.
 * @param {string} params.namespaceAccountId Namespace the project belongs to.
 * @param {string} [params.actorAccountId] Person creating it.
 * @returns {Promise<string|null>} A platform name, or null when nothing is configured.
 */
async function findConfiguredProvider({ namespaceAccountId, actorAccountId }: { namespaceAccountId: string; actorAccountId?: string; }): Promise<string | null> {
  const [first] = await listConfiguredProviders({ namespaceAccountId, actorAccountId });
  return first ?? null;
}

/**
 * Lists every platform the account can pay for, in the order the chain walks.
 *
 * The set rather than the first, which is what an interface needs to answer
 * "which platforms may I choose" without offering one that nothing can pay for.
 *
 * Nothing is decrypted, for the same reason as above: a platform name is not a
 * secret, and the one function allowed to decrypt should stay the one that is
 * about to make a provider call.
 *
 * @param {object} params Parameters.
 * @param {string} params.namespaceAccountId Namespace being acted in.
 * @param {string} [params.actorAccountId] Person acting.
 * @returns {Promise<string[]>} Distinct platform names, highest priority first.
 */
async function listConfiguredProviders({ namespaceAccountId, actorAccountId }: { namespaceAccountId: string; actorAccountId?: string; }): Promise<string[]> {
  const accountIds = [namespaceAccountId, actorAccountId].filter(
    (id, index, all) => typeof id === 'string' && all.indexOf(id) === index,
  );

  const found: string[] = [];

  for (const accountId of accountIds) {
    const rows = await AccountApiKey.findAll({
      where: { accountId, isActive: true },
      order: [['priority_order', 'ASC'], ['created_at', 'ASC']],
    });

    for (const row of rows) {
      // A stored platform is still checked against the registry: a row written
      // before a platform was withdrawn must not select an adapter that is gone.
      if (getProvider(row.provider) !== null && !found.includes(row.provider)) {
        found.push(row.provider);
      }
    }
  }

  return found;
}

/**
 * Builds the credential chain for one person acting in one namespace.
 *
 * Inside an organization the organization pays first: its credentials come
 * first in the chain, in their own priority order, and the caller's personal
 * credentials follow. A revoked, throttled or exhausted organization key
 * therefore falls through to the person's own key instead of failing the
 * request, which is the difference between an expired company card stopping one
 * purchase and stopping the whole team.
 *
 * Only ever the caller's own personal keys. Nothing here can reach a credential
 * belonging to another member.
 *
 * This is the only place a stored account credential is decrypted. When neither
 * account has a usable key and the build allows it, the built in development
 * credential is appended so the assistant runs with no configuration at all.
 * That fallback is refused in production.
 *
 * A `provider` narrows the chain to credentials for one platform, which is what
 * the translation pipeline needs: a project picks its platform and model, and
 * only a credential for that platform can pay for it. The assistant passes no
 * provider, because it takes the platform from whichever credential answers.
 *
 * @param {object} params Chain parameters.
 * @param {object} params.namespace Namespace account the caller is acting in.
 * @param {object} params.actor Authenticated account making the request.
 * @param {string} [params.provider] Platform to narrow the chain to.
 * @returns {Promise<Array<object>>} Decrypted credentials, highest priority first.
 */
async function loadDecryptedKeys({ namespace, actor, provider }: { namespace: AccountInstance; actor: AccountInstance; provider?: string; }): Promise<DecryptedKey[]> {
  const organizationKeys =
    namespace.type === 'ORG' ? await loadForAccount(namespace.id, 'ORG') : [];

  // A personal namespace is only ever reachable by the account that owns it, so
  // this is the caller's own chain in both cases: either the whole chain, or
  // the tail of it behind the organization's.
  const personalKeys = await loadForAccount(actor.id, 'USER');

  const chain = [...organizationKeys, ...personalKeys];
  const keys =
    provider === undefined ? chain : chain.filter((key) => key.provider === provider);

  if (keys.length === 0 && config.ai.allowDefaultApiKey && config.ai.defaultApiKey) {
    keys.push({
      id: null,
      accountId: null,
      origin: 'BUILT_IN',
      // Named as whatever was asked for, so the offline provider still answers
      // a project configured for it with nothing else set up anywhere.
      provider: provider ?? config.ai.defaultProvider,
      chatModel: config.ai.defaultModel,
      embeddingModel: null,
      apiKey: config.ai.defaultApiKey,
      label: 'Built in development key',
      lastFour: null,
    });
  }

  return keys;
}

/**
 * Finds the credential that should produce embeddings for an account.
 *
 * The first entry in the chain that names an embedding model wins, so an
 * organization can pay for search while a member's personal credential only
 * answers chat, or the reverse. No embedding model anywhere is a normal state
 * and returns null rather than raising.
 *
 * @param {object} params Chain parameters.
 * @param {object} params.namespace Namespace account the caller is acting in.
 * @param {object} params.actor Authenticated account making the request.
 * @returns {Promise<object|null>} Credential to embed with, or null.
 */
async function loadEmbeddingKey({ namespace, actor }: { namespace: AccountInstance; actor: AccountInstance; }): Promise<EmbeddingKey | null> {
  const keys = await loadDecryptedKeys({ namespace, actor });
  return keys.find((key): key is EmbeddingKey => typeof key.embeddingModel === 'string' && key.embeddingModel.length > 0)
    ?? null;
}

/**
 * Records the outcome of a credential attempt.
 *
 * @param {Array<object>} attempts Attempt records from the fallback executor.
 * @returns {Promise<void>}
 */
async function recordKeyAttempts(attempts: Array<KeyAttempt | KeyAttemptEvent>): Promise<void> {
  for (const attempt of attempts ?? []) {
    if (attempt.keyId === null || attempt.keyId === undefined) continue;

    if (attempt.outcome === 'SUCCESS') {
      await AccountApiKey.update(
        { lastUsedAt: new Date(), lastErrorAt: null, lastErrorReason: null },
        { where: { id: attempt.keyId } },
      );
    } else {
      await AccountApiKey.update(
        {
          lastErrorAt: new Date(),
          lastErrorReason: String(attempt.kind ?? 'FAILED').slice(0, 200),
        },
        { where: { id: attempt.keyId } },
      );
    }
  }
}

export type { DecryptedKey };
export {
  findConfiguredProvider,
  listConfiguredProviders,
  loadDecryptedKeys,
  loadEmbeddingKey,
  recordKeyAttempts,
};
