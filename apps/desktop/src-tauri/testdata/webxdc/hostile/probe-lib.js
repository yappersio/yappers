// Small helpers shared by the hostile probe. This file is imported as a module
// so the probe also proves that module scripts load across the opaque origin.

export function describeError(error) {
  if (error === null || error === undefined) return String(error);
  if (typeof error === "string") return error.slice(0, 500);
  const name = error.name || "Error";
  const message = error.message || String(error);
  return `${name}: ${message}`.slice(0, 500);
}

export function withTimeout(promise, milliseconds) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      const error = new Error(`timed out after ${milliseconds} ms`);
      error.webxdcTimeout = true;
      reject(error);
    }, milliseconds);
    Promise.resolve(promise).then(
      (value) => {
        clearTimeout(timer);
        resolve(value);
      },
      (error) => {
        clearTimeout(timer);
        reject(error);
      },
    );
  });
}

export function wait(milliseconds) {
  return new Promise((resolve) => setTimeout(resolve, milliseconds));
}
