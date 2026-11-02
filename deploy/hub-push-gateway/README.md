# Push gateway beside a mailbox

Build `hub-push-gateway` from the same checkout as the mailbox. On the host:

```sh
sudo install -d -m 0700 /root/yappers-push
sudo /opt/yappers/current/hub-push-gateway keygen --out /root/yappers-push/hpke.key
sudo install -d -m 0755 /etc/hub-push-gateway
sudo install -m 0644 deploy/hub-push-gateway/config.example.toml /etc/hub-push-gateway/config.toml
```

Keep that file, the APNs `.p8` and the FCM service-account JSON outside the repository,
owned by root with mode `0600` or `0400`. Never put private keys in the TOML file.

In `/etc/hub-push-gateway/config.toml`, fill the public provider identifiers and
remove any unused provider section. Install locally:

```sh
sudo bash deploy/hub-push-gateway/install.sh \
  --binary /opt/yappers/current/hub-push-gateway \
  --config /etc/hub-push-gateway/config.toml \
  --hpke-key /root/yappers-push/hpke.key \
  --apns-key /root/yappers-push/apns.p8 \
  --fcm-account /root/yappers-push/fcm.json
```

The installer validates ownership and permissions, creates the service account and
loads private copies with systemd `LoadCredential`. Secret file paths are configurable;
the template names the service's credential copies. Omit the flag for an unused provider.
Use `systemctl is-active hub-push-gateway` to check startup. The loopback listener is
`127.0.0.1:8450`; set the co-located mailbox's `HUB_MAILBOX_PUSH_GATEWAY` to
`http://127.0.0.1:8450` in a systemd override. Neither installer changes wake policy.

Before a phone can register, the coordinator must pin the deployed gateway's public
HPKE key and key id in `crates/hub-net/src/push.rs`. Provisioning and real provider
delivery checks happen on the host; this repository work does not deploy anything.
