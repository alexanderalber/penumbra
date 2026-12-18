# DJ gear: Pro DJ Link

Use `chan.prolink_in` to synchronise visuals with Pioneer or AlphaTheta DJ equipment
on the local network (CDJ and XDJ players or DJM mixers). Players send beat timing
directly, so you don't need a microphone and the visuals can stay in time through
breakdowns and quiet intros.

If you already use `chan.beat_analysis`, you can switch to `chan.prolink_in` and keep
bindings to `bpm`, `beat`, `tick`, `bar` and `bar_beat`.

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

To follow the tempo master, leave `player` at 0. The master is the player with its
MASTER button lit or the mixer if it controls the tempo. To follow a particular player
regardless of the master, set `player` to its number (1 to 6). The `following` channel
reports the number of the device in use.

By default, `join` is on. penumbra announces itself as device 7 so players can report
which deck is playing, which is master and which is on air. With `join` off, penumbra
listens passively. It still receives beats but has to infer the master. It uses the
mixer's beats if available, otherwise the player that has been playing longest.

If another device already uses number 7 (Beat Link Trigger, for example), the node warns. Set
`number` (in the `more` section) to a free one.

## What the channels mean

| Channel | Meaning |
|---|---|
| `bpm` | Current tempo, including the effect of the pitch fader |
| `beat`, `bar` | Rise from 0 to 1 over one beat and one four-beat bar respectively |
| `tick` | 1 for the frame in which a beat starts |
| `bar_beat` | Beat number within the bar (0 to 3), based on the player's rekordbox beat grid |
| `playing`, `on_air` | Whether the device is playing and whether its channel fader is up (requires `join`) |
| `linked` | 1 while the node receives beats |
| `pitch`, `track_bpm` | Pitch fader position in percent and the track's original tempo |
| `pN_playing`, `pN_master`, `pN_on_air`, `pN_bpm` | Status and tempo for player `N` |

If the projection lags behind the music, use `offset` to advance the beat and bar by
the projector's delay in milliseconds. Try flashing an image on `tick` and increase
`offset` until the flash coincides with the kick drum.

## Trying it without DJ gear

Open `dj-visuals` from the folder button > Examples. It runs the `music-synthwave` show
in sync with DJ equipment. If no equipment is available, the example uses MIDI clock
or, if that is also unavailable, the microphone.

Run `prolink.simulate {players: 2, bpm: 124}` to simulate two players with player 1 as
master. Run `prolink.simulate {players: 0}` to stop them. `prolink.status` reports the
ports, detected devices and outgoing keep-alive message.

## Limits

- Track titles, waveforms and the players' song structure (phrases) are not read.
- Some all-in-one units (Opus Quad, parts of the XDJ-RX series) speak Pro DJ Link only in part,
  or only to rekordbox over USB. The `devices` table shows whether a unit is heard. If it is
  not, use the [sound analysis](audio.md#tempo-and-beat).
- penumbra has not yet been tried with real DJ gear. A report of what works helps.
