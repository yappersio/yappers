/** Compare the actual committed IDB rows with the captured UI, without forcing a flush. */
export function persistedInboxMatches(document, ui) {
  if (document?.version !== 1 || !Array.isArray(document.items)) return false;
  const rows = document.items.map((item) => ({
    id: item.id,
    outcome: item.outcome ?? "pending",
    count: item.count,
    acknowledged: item.acknowledgedAt === null ? "false" : "true",
  }));
  const expected = ui.rows.map(({ id, outcome, count, acknowledged }) => ({
    id,
    outcome,
    count,
    acknowledged,
  }));
  const sort = (items) => items.sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
  const unread = rows.filter(
    (row) => row.outcome === "pending" && row.acknowledged === "false",
  ).length;
  return unread === ui.bell && JSON.stringify(sort(rows)) === JSON.stringify(sort(expected));
}

export async function readPersistedInbox(page, accountId) {
  return page.evaluate(
    (account) =>
      new Promise((resolve, reject) => {
        const request = indexedDB.open("yappers-device-inbox", 1);
        request.onupgradeneeded = () => {
          request.transaction.abort();
          request.result.close();
          reject(new Error("inbox database has not been initialized"));
        };
        request.onerror = () => reject(request.error);
        request.onblocked = () => reject(new Error("inbox database blocked"));
        request.onsuccess = () => {
          const db = request.result;
          const transaction = db.transaction("accounts", "readonly");
          const read = transaction.objectStore("accounts").get(account);
          let value;
          read.onsuccess = () => {
            value = read.result;
          };
          transaction.oncomplete = () => {
            db.close();
            resolve(value);
          };
          transaction.onerror = transaction.onabort = () => {
            db.close();
            reject(transaction.error ?? new Error("inbox read aborted"));
          };
        };
      }),
    accountId,
  );
}

export function smokeStepStatus(number, status) {
  return number === 8 ? "expected-pending" : status;
}

export function gatingStepsPassed(steps) {
  return Array.from({ length: 7 }, (_, index) => index + 1).every(
    (number) => steps.find((step) => step.number === number)?.status === "passed",
  );
}
