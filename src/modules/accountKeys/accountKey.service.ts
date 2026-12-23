import logger from '../../core/logger';
import { AccountApiKey } from '../../infrastructure/database/models';
import { getProvider } from '../../infrastructure/ai/providers';
import { encryptSecret } from '../../infrastructure/crypto/secretBox';
import { BadRequestError, NotFoundError } from '../../core/errors';
import type { AccountApiKeyAttributes, AccountApiKeyPublicJson } from '../../infrastructure/database/models';
import type { z } from 'zod';
import type { addAccountApiKeySchema, updateAccountApiKeySchema } from './accountKey.schemas';
import type { ProviderAdapter } from '../../infrastructure/ai/types';

/** A new credential, as the request schema admits it. */
type AddApiKeyInput = z.infer<typeof addAccountApiKeySchema>;

/** Changes to a credential, as the request schema admits them. */
type UpdateApiKeyInput = z.infer<typeof updateAccountApiKeySchema>;

/**
 * Account level AI credentials.
 *
 * The only credentials there are. These pay for everything the application
 * sends to a vendor: translating files inside a project and answering questions
 * in the assistant alike. A project names a platform and a model and borrows
 * the matching key from here. The rules:
 *
 *   - A key is encrypted before it is written and is never returned to a
 *     client, in any endpoint, at any role. The interface identifies a key by
 *     its label and last four characters.
 *   - Nothing here decrypts. That happens in exactly one place,
 *     `loadDecryptedKeys` in `credentialChain.service.ts`.
 *   - `priority_order` is what the fallback chain walks, so ordering is stored
 *     explicitly rather than inferred from insertion time.
 */

/**
 * Ceiling on stored credentials per account.
 *
 * Every entry is a credential the fallback chain may try, and a chain of a
 * thousand keys against a failing vendor is a thousand paid attempts.
 */
const MAX_KEYS_PER_ACCOUNT = 20;

/**
 * Validates a provider and chat model pair against the fixed registry.
 *
 * @param {string} providerName Platform name.
 * @param {string} [model] Chat model name.
 * @returns {{provider: object, chatModel: string}} Resolved pair.
 * @throws {BadRequestError} When either name is not recognised.
 */
function resolveProviderModel(providerName: string, model: string | undefined): { provider: ProviderAdapter; chatModel: string; } {
  const provider = getProvider(providerName);
  if (provider === null) {
    throw new BadRequestError(`The AI provider "${providerName}" is not supported.`);
  }

  const chatModel = model ?? provider.defaultModel;
  if (!provider.models.includes(chatModel)) {
    throw new BadRequestError(`The model "${chatModel}" is not offered by ${provider.label}.`);
  }

  return { provider, chatModel };
}

/**
 * Validates an embedding model against the platform that would serve it.
 *
 * Leaving it unset is the ordinary case, not an error: an account with no
 * embedding model chats exactly as it otherwise would and simply stores no
 * vectors. Naming one a platform does not serve is an error, and for Anthropic
 * every name is, because it serves no embeddings endpoint at all.
 *
 * @param {object} provider Resolved provider adapter.
 * @param {string|null|undefined} model Embedding model name.
 * @returns {string|null} The accepted model, or null when none was named.
 * @throws {BadRequestError} When the platform does not offer that model.
 */
function resolveEmbeddingModel(provider: ProviderAdapter, model: string | null | undefined): string | null {
  if (model === undefined || model === null || model === '') return null;

  const offered = provider.embeddingModels ?? [];
  if (offered.length === 0) {
    throw new BadRequestError(
      `${provider.label} does not serve embeddings. Leave the embedding model empty, or add a credential on a platform that does.`,
    );
  }
  if (!offered.includes(model)) {
    throw new BadRequestError(
      `The embedding model "${model}" is not offered by ${provider.label}.`,
    );
  }

  return model;
}

/**
 * Lists an account's credentials without exposing any key material.
 *
 * @param {string} accountId Account identifier.
 * @returns {Promise<Array<object>>} Masked credential summaries.
 */
async function listApiKeys(accountId: string): Promise<AccountApiKeyPublicJson[]> {
  const keys = await AccountApiKey.findAll({
    where: { accountId },
    order: [['priority_order', 'ASC'], ['created_at', 'ASC']],
  });
  return keys.map((key) => key.toPublicJson());
}

/**
 * Adds a credential to an account.
 *
 * @param {string} accountId Account identifier.
 * @param {object} input Validated payload.
 * @returns {Promise<object>} Masked credential summary.
 * @throws {BadRequestError} When the account already holds the maximum.
 */
async function addApiKey(accountId: string, input: AddApiKeyInput): Promise<AccountApiKeyPublicJson> {
  const existingCount = await AccountApiKey.count({ where: { accountId } });
  if (existingCount >= MAX_KEYS_PER_ACCOUNT) {
    throw new BadRequestError(
      `An account may hold ${MAX_KEYS_PER_ACCOUNT} AI credentials. Remove one before adding another.`,
    );
  }

  const { provider, chatModel } = resolveProviderModel(input.provider, input.chat_model);
  const embeddingModel = resolveEmbeddingModel(provider, input.embedding_model);

  // Appending to the end of the chain is the least surprising default: a new
  // key should not silently displace the one already in use.
  const priorityOrder = input.priority_order ?? existingCount + 1;

  const key = await AccountApiKey.create({
    accountId,
    provider: input.provider,
    chatModel,
    embeddingModel,
    apiKey: encryptSecret(input.api_key),
    label: input.label ?? null,
    lastFour: input.api_key.slice(-4),
    priorityOrder,
    isActive: input.is_active ?? true,
  });

  logger.info('Account API key added.', { accountId, keyId: key.id, priorityOrder });
  return key.toPublicJson();
}

/**
 * Updates a credential's metadata.
 *
 * The stored secret can be replaced but never read back.
 *
 * @param {string} accountId Account identifier.
 * @param {string} keyId Credential identifier.
 * @param {object} input Validated payload.
 * @returns {Promise<object>} Masked credential summary.
 * @throws {NotFoundError} When the credential does not belong to the account.
 */
async function updateApiKey(accountId: string, keyId: string, input: UpdateApiKeyInput): Promise<AccountApiKeyPublicJson> {
  // The `accountId` predicate is what stops a caller from editing a credential
  // that belongs to another namespace by guessing its identifier.
  const key = await AccountApiKey.findOne({ where: { id: keyId, accountId } });
  if (key === null) {
    throw new NotFoundError('That API key does not exist on this account.');
  }

  const updates: Partial<AccountApiKeyAttributes> = {};

  const platformChanged = input.provider !== undefined && input.provider !== key.provider;

  if (input.provider !== undefined || input.chat_model !== undefined) {
    const providerName = input.provider ?? key.provider;
    // Changing platform without naming a model falls back to that platform's
    // default, because the previous model almost certainly does not exist there.
    const model = input.chat_model ?? (platformChanged ? undefined : key.chatModel);
    const resolved = resolveProviderModel(providerName, model);
    updates.provider = providerName;
    updates.chatModel = resolved.chatModel;
  }

  if (input.embedding_model !== undefined || platformChanged) {
    const { provider } = resolveProviderModel(
      updates.provider ?? key.provider,
      updates.chatModel ?? key.chatModel,
    );
    // Moving platform drops an embedding model the new one cannot serve rather
    // than failing the whole update, since the caller was changing platform and
    // not asking anything about embeddings.
    const wanted = input.embedding_model !== undefined ? input.embedding_model : key.embeddingModel;
    const offered = provider.embeddingModels ?? [];
    updates.embeddingModel =
      input.embedding_model === undefined && (wanted === null || !offered.includes(wanted))
        ? null
        : resolveEmbeddingModel(provider, wanted);
  }

  if (input.label !== undefined) updates.label = input.label;
  if (input.priority_order !== undefined) updates.priorityOrder = input.priority_order;
  if (input.is_active !== undefined) updates.isActive = input.is_active;
  if (input.api_key !== undefined) {
    updates.apiKey = encryptSecret(input.api_key);
    updates.lastFour = input.api_key.slice(-4);
    updates.lastErrorAt = null;
    updates.lastErrorReason = null;
  }

  await key.update(updates);
  logger.info('Account API key updated.', { accountId, keyId });
  return key.toPublicJson();
}

/**
 * Reorders an account's credentials in one operation.
 *
 * @param {string} accountId Account identifier.
 * @param {string[]} orderedKeyIds Credential identifiers, highest priority first.
 * @returns {Promise<Array<object>>} Masked credential summaries in the new order.
 * @throws {BadRequestError} When the list does not match the account's keys.
 */
async function reorderApiKeys(accountId: string, orderedKeyIds: string[]): Promise<AccountApiKeyPublicJson[]> {
  const keys = await AccountApiKey.findAll({ where: { accountId } });
  const known = new Set(keys.map((key) => key.id));

  if (orderedKeyIds.length !== known.size || !orderedKeyIds.every((id) => known.has(id))) {
    throw new BadRequestError('The order must list every API key on this account exactly once.');
  }

  await Promise.all(
    orderedKeyIds.map((id, index) =>
      AccountApiKey.update({ priorityOrder: index + 1 }, { where: { id, accountId } }),
    ),
  );

  logger.info('Account API keys reordered.', { accountId });
  return listApiKeys(accountId);
}

/**
 * Removes a credential.
 *
 * @param {string} accountId Account identifier.
 * @param {string} keyId Credential identifier.
 * @returns {Promise<void>}
 * @throws {NotFoundError} When the credential does not belong to the account.
 */
async function removeApiKey(accountId: string, keyId: string): Promise<void> {
  const deleted = await AccountApiKey.destroy({ where: { id: keyId, accountId } });
  if (deleted === 0) {
    throw new NotFoundError('That API key does not exist on this account.');
  }
  logger.info('Account API key removed.', { accountId, keyId });
}

export {
  listApiKeys,
  addApiKey,
  updateApiKey,
  reorderApiKeys,
  removeApiKey,
  resolveProviderModel,
  resolveEmbeddingModel,
  MAX_KEYS_PER_ACCOUNT,
};
