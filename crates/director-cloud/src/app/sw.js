// Shows what Director sends to this phone. The browser has decrypted it
// already; the push service and the relay never could.

self.addEventListener("push", (e) => {
  let n = {};
  try {
    n = e.data.json();
  } catch {}
  e.waitUntil(
    self.registration.showNotification(String(n.title || "Director"), {
      body: String(n.body || ""),
      tag: String(n.tag || "director"),
      icon: "/icon.svg",
    }),
  );
});

self.addEventListener("notificationclick", (e) => {
  e.notification.close();
  e.waitUntil(
    self.clients.matchAll({ type: "window" }).then((all) => (all.length ? all[0].focus() : self.clients.openWindow("/"))),
  );
});
