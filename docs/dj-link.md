# DJ gear: Pro DJ Link

`chan.prolink_in` gives tempo, beat and bar from Pioneer and AlphaTheta DJ gear on the
network: CDJ and XDJ players and DJM mixers. The players send their beats themselves. The beat
therefore holds through breakdowns and quiet intros, and no microphone is needed.

The channels are named as those of `chan.beat_analysis` (`bpm`, `beat`, `tick`, `bar`,
`bar_beat`). A patch made for the sound analysis works with the DJ gear when one node replaces
the other.

## Connecting

1. Connect this computer with a LAN cable to the DJ network: the mixer's LINK port, the
   players' switch, or the LINK port of a standalone unit.
2. Turn the players on. Load a track that rekordbox has analysed: only such tracks send beats.
3. Add `chan.prolink_in` (Tab > chan > prolink_in). Its `devices` output lists every device
   heard within a few seconds.

Without a DHCP server the players pick an address of their own (169.254.x.x). Windows does the
same on a cable without DHCP.

The first time, Windows asks whether penumbra may use the network. Allow it, and tick public
networks too: Windows counts a cable straight to DJ gear without DHCP as a public network. If
the question was answered with no, the `devices` table stays empty. Allow penumbra under
Windows Security > Firewall > Allow an app through firewall.

rekordbox on the same computer holds the ports penumbra needs (UDP 50000 to 50002). The node
then says which port it cannot open. Close rekordbox, or run penumbra on another computer.

## Which device is followed

With `player` at 0 the node follows the tempo master: the player whose MASTER button is lit, or
the mixer when it is master. With `join` on (the default), penumbra announces itself to the
players as device 7. The players then send which deck plays, which is master and which is on
air. With `join` off, penumbra only listens. The beats still come, but the master is guessed:
a mixer's beats if there are any, otherwise the player that has played longest.

A number from 1 to 6 in `player` follows that player, whatever the master. `following` reads
the number of the device followed.

If another device already uses number 7 (Beat Link Trigger, for example), the node warns. Set
`number` (in the `more` section) to a free one.

## What the channels mean

| Channel | Meaning |
|---|---|
| `bpm` | Tempo of the device followed, with its pitch fader in |
| `beat`, `bar` | Rise from 0 to 1 over a beat and over a bar of 4 beats |
| `tick` | 1 in the frame a beat begins |
| `bar_beat` | The beat within the bar, 0 to 3, as the player counts it from rekordbox's beat grid |
| `playing`, `on_air` | The device followed plays; its channel fader is up (needs `join`) |
| `linked` | 1 while its beats arrive |
| `pitch`, `track_bpm` | Pitch fader in percent, the track's own tempo |
| `pN_playing`, `pN_master`, `pN_on_air`, `pN_bpm` | The same per player, `N` its number |

`offset` moves beat and bar ahead by milliseconds, to make up for the projector's delay. Set it
by eye: flash something on `tick` and raise `offset` until the flash meets the kick.

## Trying it without DJ gear

The example `dj-visuals` (folder button > Examples) plays the show of the example
`music-synthwave` to the DJ gear. Without DJ gear it follows a MIDI clock, and the microphone
when there is neither.

`prolink.simulate {players: 2, bpm: 124}` starts two simulated players inside penumbra. Player
1 is master. `prolink.simulate {players: 0}` stops them. `prolink.status` shows the ports, the
devices heard and the keep-alive sent.

## Limits

- Track titles, waveforms and the players' song structure (phrases) are not read.
- Some all-in-one units (Opus Quad, parts of the XDJ-RX series) speak Pro DJ Link only in part,
  or only to rekordbox over USB. The `devices` table shows whether a unit is heard. If it is
  not, use the [sound analysis](audio.md#tempo-and-beat).
- penumbra has not yet been tried with real DJ gear. A report of what works helps.
