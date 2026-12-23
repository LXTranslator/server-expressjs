import fs from 'node:fs/promises';
import config from '../../config';
import logger from '../../core/logger';
import { resolveWithinDirectory } from '../../core/filename';

/**
 * The archived copy of each upload on disk.
 */

/**
 * Resolves where a file's archived copy lives.
 *
 * The name is the file's own identifier, a server generated UUID, rather than a
 * fresh random one. That is what makes the path derivable later, which is what
 * lets the copy be deleted with the row instead of accumulating forever. The
 * client's filename still never reaches a path.
 *
 * `String()` on the project id is not decoration. The column is an INTEGER, and
 * `path.resolve` throws a TypeError on a number rather than coercing it — which
 * is precisely what used to happen here, silently, inside a catch.
 *
 * @param {string|number} projectId Owning project.
 * @param {string} fileId File identifier.
 * @returns {{directory: string, storedPath: string}} Contained paths.
 * @throws {BadRequestError} When either would escape the storage root.
 */
function resolveUploadPath(projectId: string | number, fileId: string): { directory: string; storedPath: string; } {
  const directory = resolveWithinDirectory(config.upload.storageDir, String(projectId));
  const storedPath = resolveWithinDirectory(directory, `${String(fileId)}.json`);
  return { directory, storedPath };
}

/**
 * Writes the verified upload to disk under the file's own identifier.
 *
 * @param {string|number} projectId Owning project.
 * @param {string} fileId File identifier, which becomes the name.
 * @param {Buffer} buffer Verified bytes.
 * @returns {Promise<string|null>} Stored path, or null when storage failed.
 */
async function persistRawUpload(projectId: string | number, fileId: string, buffer: Buffer): Promise<string | null> {
  try {
    const { directory, storedPath } = resolveUploadPath(projectId, fileId);
    await fs.mkdir(directory, { recursive: true });
    await fs.writeFile(storedPath, buffer, { mode: 0o640 });
    return storedPath;
  } catch (error) {
    // Archiving the original is useful but not essential; the parsed content is
    // already in the database, so a storage failure must not fail the upload.
    logger.error('Could not archive the uploaded file.', { projectId, message: (error as Error).message });
    return null;
  }
}

/**
 * Removes a file's archived copy, if it has one.
 *
 * Best effort, like the write. A copy that cannot be removed is worth a log
 * line and nothing more: failing the delete would leave the row behind too,
 * which is strictly worse than leaving one orphaned file on disk.
 *
 * @param {string|number} projectId Owning project.
 * @param {string} fileId File identifier.
 * @returns {Promise<void>}
 */
async function removeRawUpload(projectId: string | number, fileId: string): Promise<void> {
  try {
    const { storedPath } = resolveUploadPath(projectId, fileId);
    await fs.rm(storedPath, { force: true });
  } catch (error) {
    logger.error('Could not remove the archived upload.', { projectId, fileId, message: (error as Error).message });
  }
}

export { resolveUploadPath, persistRawUpload, removeRawUpload };
