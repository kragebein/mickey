# KVM Switch

KVM Switch moves one or more shared displays with Mickey’s keyboard and mouse
between two paired PCs. Each display has its own controller PC and an input
for each computer. Choose whichever PC can send DDC/CI commands to that
display. Windows uses the physical monitor API and Linux uses I²C display
adapters. Check DDC/CI in the monitor menu and Linux device permissions if
a display does not respond. Some monitors stop accepting commands over an
inactive input.

## Set up

1. Update Mickey on **both PCs** to a build with the plugin snapshot exchange.
   Install KVM Switch 0.2.0 or later on each PC by extracting the ZIP into the
   folder shown under **Settings → Plugins**. For an upgrade, close the plugin
   window and disable the old plugin before replacing its folder. On Windows,
   open Mickey settings from the Start menu in the regular desktop session.
2. On each PC, select **Refresh plugins** and enable **KVM Switch**. The
   plugins exchange their monitor lists over Mickey’s authenticated data link.
   Both PCs should use Mickey’s normal two-way configuration.
3. Open **Configure** on either PC and choose its paired partner. Use
   **Add monitor** for each shared display. In each row select a controller,
   choose a monitor from that controller’s list, and select the actual port
   wired to each named PC. For example, two monitors can both use Fedora as
   controller while using different HDMI and DisplayPort assignments.
4. Select **Apply**. The editor shows **Setup saved on both PCs** after the
   partner confirms it. Use the usual Mickey handoff hotkey to switch all
   mapped monitors. Each controller writes only to its own rows. Remove a row
   and apply to stop switching a particular display.

Port assignments are keyed by PC identity and look the same from either
editor. A disconnected PC catches up when both plugins run again. A newer
saved revision wins. If both PCs save from exactly the same revision while
apart, their public keys break the tie. An open editor with unsaved changes
asks you to reload before overwriting a newer saved setup.

The previous single-monitor configuration becomes the first row for that
pair. The upgrade keeps the old settings file and writes shared revisions to a separate file. A pair with two different old setups converges on one revision. Review
its rows after upgrading. Incoming keyboard departures are interpreted as a
return to the paired partner, as in the original two-PC setup.

On Windows, opening the editor lists physical monitors by name and device
identifier. **Refresh devices** also asks each monitor for its current input.
If Windows display discovery takes too long, the editor reports the timeout
and lets you retry. Saved mappings remain available when peer discovery
times out.

## Build and package

Run these commands from the repository root on Linux. The result extracts to
a folder named `monitor-input`.

```sh
cargo build --locked --release -p mickey-monitor-input
python3 tools/licenses/third_party_licenses.py x86_64-unknown-linux-gnu > target/release/THIRD-PARTY-LICENSES.txt
python3 tools/package-plugin.py plugins/monitor-input/plugin.json target/release/mickey-monitor-input target/kvm-switch-linux-x64.zip LICENSE target/release/THIRD-PARTY-LICENSES.txt
```

For a native x64 Windows build, run the same Cargo command. Generate the
notices for `x86_64-pc-windows-msvc` and pass
`target/release/mickey-monitor-input.exe` as the executable, with
`target/kvm-switch-windows-x64.zip` as the output. The packager gives the
executable the standard name for the platform. For other architectures, use
the target triple for that build.
