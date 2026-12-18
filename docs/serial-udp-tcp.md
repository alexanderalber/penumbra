# Serial, UDP and TCP

Use `chan.data_in` (Tab > chan > data_in) to read numbers and text from an Arduino
connected by USB, a network sensor or another program. You can bind parameters to the
numeric channels and inspect recent messages in a table. Use `out.data` (Tab > out > data)
to send channels and table rows over the same transports. For OSC use `chan.osc_in`
and `out.osc`. For lighting protocols see [DMX](dmx.md).

## Reading

1. Add `chan.data_in` and choose a `transport`.
   - `udp` receives datagrams on `port` (default 7000).
   - `tcp_listen` accepts connections from up to 16 clients at once on `port`.
   - `tcp_connect` connects to a server at `host` and `port` and reconnects if the
     connection drops.
   - `serial` opens the port specified by `serial` (for example `COM3` or `/dev/ttyACM0`)
     at the selected `baud` rate with 8 data bits, no parity and 1 stop bit. If only one
     port is available, you can leave the field empty. Run `net.ports` to list ports.
2. Select a `format` from the options below. On a stream, `delimiter` marks the end
   of a message (`\n` by default). For lines and JSON the parser ignores `\r` before
   `\n`. UDP treats each datagram as a message but can also split it into lines at
   the delimiter.
3. Bind a parameter to one of the node's output channels.

By default, `udp` and `tcp_listen` accept data only from the same computer. Enable
`lan` to receive data from other computers. Windows may ask for network access.

## Formats

- **lines:** `1023,512,0` makes `chan0`, `chan1`, `chan2`. `x=1 y:2` and `temp: 21.5` make named
  channels. `names` renames the unnamed fields in order: `x y z` makes `1,2,3` into x, y and z, and `-`
  leaves a field out. A line splits at commas, semicolons or tabs, else at spaces (`split` picks one).
  A field that is not a number shows only in the table.
- **json:** one value per line. Over UDP a whole datagram is one value (pretty-printed JSON
  works); a datagram that does not parse as a whole is split into lines. `{"temp": 21.5, "acc": {"x": 1}, "xy": [0.5, 0.2]}` makes `acc_x`,
  `temp`, `xy_0` and `xy_1` (keys come in alphabetical order). `true` is 1, `false` 0. A top-level array
  `[1, 2]` makes `chan0` and `chan1`, named by `names` like lines.
- **bytes:** each byte a channel, 0 to 255. On a stream, a message ends at the delimiter. With an empty
  `delimiter`, a message is `length` bytes, or with `length` 0 whatever one read brings.

A channel holds its latest number until a message sets it again. The `table` output has the names
as its first row, then the last `rows` messages, the newest last.

## Sending

`out.data` sends one message for its `chans` input and one for each row in `table`.
The node sends up to `rate` batches per second. Each batch can contain up to 1024
messages. The node warns if it has to omit rows.

- **lines.** Channels produce `0.5,1` or, with `names` on, `x:0.5,y:1`. Use `separator`
  to change the separator between values or table cells.
- **json.** Channels produce an object such as `{"x":0.5,"y":1}`. Each table row produces
  an array such as `["go",1]`.
- **bytes.** Each channel produces one byte, rounded and clamped to 0 through 255. Numeric
  table cells produce bytes and other cells produce text. A row containing `AT`, `13`
  and `10` sends `AT\r\n`.

Set `send` to `changes` to transmit updates when a message changes. UDP also resends
all messages once a second in case a datagram was lost. TCP and serial connections
receive the latest messages when they open or reconnect, without periodic retransmission.

On a stream, `delimiter` terminates each message. UDP sends one datagram per message
without the delimiter. `tcp_connect` sends to `host` and `tcp_listen` sends to every
connected client.

## One device both ways

If `chan.data_in` and `out.data` use the same serial port or the same `tcp_connect` host
and port, they share one connection. For example, you can send a request through
`out.data` and read the reply through `chan.data_in`.

The node that first opens a serial port determines the baud rate. Other nodes warn
if their `baud` settings differ. If the first node is removed or changes its `baud`
setting, the port reopens at the rate set by the oldest remaining node.

## When something goes wrong

- **Invalid messages.** The node counts and drops malformed JSON and messages longer
  than `max` bytes. Its warning shows the most recent reason.
- **Lost connection.** If the TCP server stops or you unplug a USB cable, the channels
  retain their values and the node displays a warning. Retries start after 0.5 seconds.
  The interval doubles until it reaches 5 seconds. The same applies if another program
  has the serial port open. For a UDP or TCP listening port already in use, the node
  retries every second.
- **Slow receiver.** A connection can queue up to 1 MiB. A serial port can queue roughly
  one second of data at its baud rate. The node drops excess messages and warns.
- **Limits.** Each node supports up to 1024 channels and 256 table columns. Each message
  can contain up to 1024 fields and each text cell up to 4096 characters. The node
  counts omitted names.

## Commands

- `net.ports`: the serial ports of this machine.
- `net.status`: every link with its readers and writers, open or not, the bound address (the port
  that `port` 0 got), who is connected, bytes and messages, drops with the last reason.

Serial has not been tried with a real device yet. Its framing, parsing and reconnecting are the same
code as for TCP, and that code is tested over loopback.

## Trying it without a device

Set a `chan.data_in` to its defaults (UDP, port 7000) and send it a line from Python:

```python
import socket
socket.socket(socket.AF_INET, socket.SOCK_DGRAM).sendto(b"x=0.5 y=0.25\n", ("127.0.0.1", 7000))
```

The node then has channels `x` and `y`. An Arduino sketch that prints `Serial.println(analogRead(A0));`
at `Serial.begin(9600)` gives `chan0` with `transport` `serial`.
