# USB Port Sharing

Share one physical USB port between two paired Mickey PCs. The port can be empty when you select it. A device plugged in later goes to the PC that has keyboard focus. The receiving OS loads the device's usual driver.

## Set up the pair

1. Install the plugin folder on both PCs in the directory shown in **Settings → Plugins**, refresh the list and open **USB Port Sharing → Configure**.
2. Choose **Share a port here** on the computer with the physical socket. Select its paired PC and port. If the socket is hard to identify, plug in a recognizable device and click **Refresh ports and PCs**. To use a socket on a hub, select the downstream port.
3. Choose **Receive from a paired PC** on the other computer and select the host. Install the USB/IP software for each role, then use **Set up USB drivers on this PC**. The OS may ask for administrator approval.
4. Enable USB sharing on both PCs and click **Apply**. Move keyboard focus to the receiver. After restarting Mickey, move focus home and back once. The settings window shows attachment or the OS's reason for delaying a handoff.

| Operating system | To share a port | To receive a device |
| --- | --- | --- |
| Fedora | Install the `usbip` package. Setup loads the host driver and starts a loopback-restricted systemd service for this boot. | Install `usbip`. Setup loads the virtual host controller for this boot. |
| Windows x64 | Install [usbipd-win](https://github.com/dorssel/usbipd-win/releases) in its default location. Setup blocks inbound LAN access to TCP 3240, including direct connections from other USB/IP clients on the LAN. | Install the [usbip-win2 client and its signed virtual USB controller driver](https://github.com/vadimgrn/usbip-win2/releases) in the default location. |

Allow the paired receiver to reach the host on TCP at the host's Mickey input port plus four (normally 4246). Pairing and session keys use the existing Mickey link. USB traffic uses an authenticated, encrypted connection for the selected device. Only one PC can use it at a time. To switch which PC supplies the physical socket, return the device and swap the roles in both settings windows.

## Drives and focus

Reads and writes together use up to the host's **Storage bandwidth limit**, initially 8 Mbit/s (about 1 MB/s before overhead). Set it below the link's available bandwidth to leave room for the game. Changes to the cap apply to the next attachment.

On a focus change, Mickey asks the OS to release the drive. On Linux it unmounts the drive's filesystems and refuses handoff for active mapped volumes or swap. Windows can veto device removal. Close open files if the drive is busy. Keyboard focus changes immediately and the plugin retries while the receiving computer still owns the drive.

Before shutting down Mickey, disabling the plugin in the main list, or unplugging the network cable, return the drive and wait for the local status. Losing the USB connection during a write has the same risk as unplugging the drive. Device compatibility and timing depend on the USB/IP drivers and the network.

## Build

Run `cargo build --release -p mickey-usb-port` and `cargo test --release -p mickey-usb-port`. Package the resulting binary with the manifest and notices using the [plugin packaging instructions](../../docs/plugins.md).
