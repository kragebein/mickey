# Monitor input

Move Mickey's keyboard and mouse between two paired PCs and a shared monitor
follows. The controller sends DDC/CI input-source commands over its own
display cable. Windows uses the physical monitor API and Linux uses I²C
display adapters. Both directions work with the keyboard on either PC.

## Set up

1. Use a Mickey build with plugin API 1. In the usual two-way configuration,
   either PC can be the controller. Choose the PC whose connection can send
   DDC/CI to the monitor. For a laptop behind a dock that blocks DDC/CI,
   choose the directly connected desktop. Enable DDC/CI in the monitor menu
   if the monitor has that setting. Linux also needs access to the monitor's
   I²C device.
2. On the controller, extract the plugin ZIP into the directory shown by
   **Settings → Plugins**, then choose **Refresh plugins**. On Windows, open
   Mickey settings from the Start menu in your regular desktop session.
3. Choose **Configure** beside **Monitor input**. Set **Controller PC** to
   this PC and **Other PC** to its paired partner. Choose the shared monitor
   and the port each PC is physically connected to, for example **HDMI-1**
   for the desktop and **DP** for the laptop. Choose **Apply**.
4. Enable **Monitor input** on the controller. Use your usual Mickey handoff
   hotkey and switch back to check both inputs. Only the controller needs
   the plugin. Disabling it preserves the port assignments.

The other PC must send Mickey focus notifications. An incoming keyboard
leaving the controller is interpreted as a return to its paired partner.
This mapping is intended for a two-PC setup. Monitors that stop accepting
DDC/CI over an inactive input may only switch in one direction.

## Build and package

Run these commands from the repository root on Linux. The result extracts to
a folder named `monitor-input`.

```sh
cargo build --locked --release -p mickey-monitor-input
python3 tools/licenses/third_party_licenses.py x86_64-unknown-linux-gnu > target/release/THIRD-PARTY-LICENSES.txt
python3 tools/package-plugin.py plugins/monitor-input/plugin.json target/release/mickey-monitor-input target/monitor-input-linux-x64.zip LICENSE target/release/THIRD-PARTY-LICENSES.txt
```

For a native x64 Windows build, run the same Cargo command. Generate the
notices for `x86_64-pc-windows-msvc` and pass
`target/release/mickey-monitor-input.exe` as the executable, with
`target/monitor-input-windows-x64.zip` as the output. The packager gives the
executable the standard name for the platform. For other architectures, use
the target triple for that build.

The plugin reads the same per-user port assignments as the monitor-input
prototype. Its enable switch is under Mickey's Plugins tab.
