// A valid service worker body: registration must still fail on an opaque origin.
self.addEventListener("install", () => {
  self.skipWaiting();
});
