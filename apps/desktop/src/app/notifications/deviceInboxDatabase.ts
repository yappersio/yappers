/** The open account's inbox on this device: an IndexedDB database of its own, never synced. */
import { DEVICE_INBOX_DATABASE, openAccountDatabase } from "../../shared/storage/scopedStorage";

let opening: Promise<IDBDatabase> | null = null;
function database(): Promise<IDBDatabase> {
  if (opening) return opening;
  opening = new Promise((resolve, reject) => {
    const request = openAccountDatabase(DEVICE_INBOX_DATABASE, 1);
    if (request === null) {
      opening = null;
      reject(new Error("inbox_storage_unavailable"));
      return;
    }
    request.onupgradeneeded = () => request.result.createObjectStore("accounts");
    request.onsuccess = () => {
      const db = request.result;
      db.onversionchange = () => {
        db.close();
        opening = null;
      };
      resolve(db);
    };
    request.onerror = () => {
      opening = null;
      reject(request.error);
    };
    request.onblocked = () => {
      opening = null;
      reject(new Error("inbox_storage_blocked"));
    };
  });
  return opening;
}
export async function readDeviceInbox(accountId: string): Promise<unknown> {
  const db = await database();
  return new Promise((resolve, reject) => {
    const request = db.transaction("accounts").objectStore("accounts").get(accountId);
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}
export async function writeDeviceInbox(accountId: string, document: unknown): Promise<void> {
  const db = await database();
  return new Promise((resolve, reject) => {
    const transaction = db.transaction("accounts", "readwrite");
    transaction.objectStore("accounts").put(document, accountId);
    transaction.oncomplete = () => resolve();
    transaction.onerror = () => reject(transaction.error);
    transaction.onabort = () => reject(transaction.error ?? new Error("inbox_storage_aborted"));
  });
}

/** Account lifecycle erasure waits for the transaction, not just its request. */
export async function clearDeviceInbox(accountId?: string): Promise<void> {
  const db = await database();
  await new Promise<void>((resolve, reject) => {
    const transaction = db.transaction("accounts", "readwrite");
    const accounts = transaction.objectStore("accounts");
    if (accountId) accounts.delete(accountId);
    else accounts.clear();
    transaction.oncomplete = () => resolve();
    transaction.onerror = () => reject(transaction.error);
    transaction.onabort = () => reject(transaction.error ?? new Error("inbox_storage_aborted"));
  });
}
