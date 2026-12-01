# Microphone Sharing

Share a headset with a game on a paired PC. Either Windows or Linux can host the headset. The game keeps its recording device when keyboard focus returns home. The shared game sound settings still control where you hear the game.

## Set up the pair

1. Install the microphone plugin folder on both PCs in the directory shown in **Settings → Plugins**. Refresh the list and enable **Microphone Sharing**.
2. Open **Configure** on each PC, check **Enable microphone sharing on this PC**, and choose the other PC. Consent is local and starts unchecked.
3. On either PC, choose the headset by its PC and microphone name. The choice syncs across the pair. The plugin captures only that device. Switching the keyboard to the other PC starts forwarding when both endpoints confirm the handoff. Switch away or uncheck sharing to stop.
4. On the receiving PC select the recording device below in the game. For games that only accept the default microphone, select that device in the OS's sound settings. Use the physical headset on its own PC for local games.

| Receiving PC | Game microphone | Required software |
|---|---|---|
| Linux | Mickey Microphone | PipeWire with pw-cat and pw-dump. The plugin creates the virtual source while receiving is configured. |
| Windows | CABLE Output (VB-Audio Virtual Cable) | Install [VB-CABLE](https://vb-audio.com/Cable/) separately. Keep the game sound on the usual speakers or headphones. The plugin renders incoming voice to CABLE Input. |

The source PC uses its selected PipeWire or Windows recording device. Windows microphone access for desktop apps must be enabled. A Windows PC that only sends its headset mic does not need VB-CABLE. If you connect the headset to the other PC, choose it in the plugin again. A missing selected mic stays silent. The level meter helps distinguish incoming speech from silence.

## Network and focus

The plugin uses the paired Mickey data link for device names, focus, the selected route, and a fresh audio key. Audio uses Mickey's authenticated, replay-protected stereo packets over UDP on each PC's input port plus three (normally 4245). Allow this bidirectionally between the paired PCs on your LAN. Each peer must be in Mickey's paired PC configuration with a reachable address. Both Mickey installations must support plugin exchange. If the recognition of keyboard focus was interrupted during restart, move focus away and back.

Only microphone choices sync. Turning off the local checkbox stops the local audio worker and all microphone exchanges. A peer whose status stops updating expires after three seconds. The plugin never installs audio drivers.

## Build

Run `cargo build --release -p mickey-microphone` for the local OS. Use the [plugin packaging instructions](../../docs/plugins.md) with this directory's manifest and the built mickey-microphone executable.
