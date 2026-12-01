# Desktop plugins (API 1)

A package is a directory named after its ID. Copy it into the location shown
in **Settings → Plugins**, refresh, and enable it. Each PC makes its own
choice. Disable a package before replacing or removing its folder. Plugins
are native programs with your desktop user's permissions. Install only code
you trust.

The directory contains `plugin.json` and an executable named `plugin` on
Unix or `plugin.exe` on Windows. Include the runtime files and license notices
the executable needs. Build once for each supported operating system and
architecture. The API works with any language that reads standard input.
The manifest for a package installed as `example-focus` looks like this:

```json
{"api":1,"id":"example-focus","name":"Focus indicator","version":"1.0.0","settings":true}
```

IDs contain lowercase ASCII letters, digits or hyphens (1–64 characters).
The host runs the executable with its package directory as working directory.
`MICKEY_BIN` points to the Mickey CLI. Use a per-user settings directory for
mutable data. Keep the package directory suitable for replacement on update.

* **run** receives newline-delimited UTF-8 JSON events on stdin. Exit on EOF.
  The host starts enabled packages and stops disabled ones, typically within a
  second. It restarts failed or unresponsive consumers. Delivery is live with
  no replay. The first event is `{"version":1,"event":"ready"}`. Ignore events
  and versions you do not understand.
* **settings** opens the plugin's own window when a user chooses Configure.
  Omit this capability or set it to false for a plugin without settings.

| Event | Fields |
|---|---|
| local_handoff | `from` and `to` are public keys, or null for this PC. The local keyboard moved between those endpoints. |
| peer_entered / peer_left | `peer` identifies the authenticated PC whose input arrived at or left this PC. A departure does not identify the final destination. |

Run `mickey events` to inspect this stream and `mickey peers --keys` for
paired names and public keys. The network protocol and pairing remain
compatible with peers that already report focus. Plugins run in the desktop
session under an ordinary user, including when the Windows input daemon runs
as administrator. Open settings from the Start menu to manage them there.

To distribute a build, run the helper from the checkout. Supply the compiled
executable for the recipient's platform (executable permission on Unix,
`.exe` on Windows), a new output filename, and any runtime files or notices:

```sh
python3 tools/package-plugin.py example-focus/plugin.json build/focus example-focus-linux.zip LICENSE
```

Extract the ZIP inside the directory shown in the Plugins tab. The ZIP contains
the ID directory. Focus events require a running Mickey source on the controller
PC (the default configuration also allows it to receive input).

The [KVM Switch plugin](../plugins/monitor-input/README.md) is a complete
example with native Windows and Linux backends and a separate settings window.

Plugins can exchange a small JSON object with a paired PC using
`mickey plugins exchange <plugin-id> <peer-public-key>`. Write one compact
JSON object (up to 16 KiB) to stdin. The command queues it on the encrypted
peer data link and prints the last object received from that peer for the
same ID, or `null` if none arrived within 35 seconds. The reply can predate
the outgoing message. Publish periodically while enabled for discovery and
reconnects. An older peer ignores the message.

The [Microphone Sharing plugin](../plugins/microphone/README.md) exchanges device choices and stream keys. Its live microphone audio travels over a separate encrypted UDP stream.
