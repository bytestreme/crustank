const WEBTRANSPORT_PATIENCE_MS = 3000;

export async function connect(options) {
  return (await openWebTransport(options)) ?? openWebSocket(options);
}

function openWebSocket({ server, room, secure, watch, onOpen, onClose, onMessage }) {
  const socket = new WebSocket(`${secure ? "wss" : "ws"}://${server}${room}/${watch ? "watch" : "ws"}`);
  socket.binaryType = "arraybuffer";
  socket.addEventListener("open", () => onOpen("WebSocket"));
  socket.addEventListener("close", onClose);
  socket.addEventListener("message", (event) => {
    onMessage(new Uint8Array(event.data));
  });
  return {
    loses: false,
    isOpen: () => socket.readyState === WebSocket.OPEN,
    send: (bytes) => socket.send(bytes),
    close: () => socket.close(),
  };
}

async function openWebTransport({ server, room, watch, onlyWebSocket, onOpen, onClose, onMessage }) {
  if (onlyWebSocket || !("WebTransport" in window)) {
    return null;
  }
  const trust = await howToTrust(server);
  if (trust === null) {
    return null;
  }
  const transport = new WebTransport(`https://${server}${room}/wt${watch ? "/watch" : ""}`, trust);
  let open = false;
  transport.closed
    .catch(() => {})
    .finally(() => {
      if (open) {
        open = false;
        onClose();
      }
    });
  const tooLate = new Promise((_, reject) => {
    setTimeout(() => reject(new Error("no answer over UDP")), WEBTRANSPORT_PATIENCE_MS);
  });
  try {
    await Promise.race([transport.ready, tooLate]);
  } catch {
    transport.close();
    return null;
  }
  open = true;
  onOpen("WebTransport");

  const datagrams = transport.datagrams;
  const writer = (datagrams.createWritable?.() ?? datagrams.writable).getWriter();
  readDatagrams(datagrams.readable, onMessage).catch(() => {});
  readStreams(transport.incomingUnidirectionalStreams, onMessage).catch(() => {});
  return {
    loses: true,
    isOpen: () => open,
    send: (bytes) => writer.write(bytes).catch(() => {}),
    close: () => transport.close(),
  };
}

async function howToTrust(server) {
  try {
    const answer = await fetch(`${location.protocol}//${server}/certificate`);
    if (!answer.ok) {
      return null;
    }
    const pairs = (await answer.text()).match(/../g);
    if (pairs === null) {
      return {};
    }
    const value = Uint8Array.from(pairs, (pair) => Number.parseInt(pair, 16));
    return { serverCertificateHashes: [{ algorithm: "sha-256", value }] };
  } catch {
    return null;
  }
}

async function readDatagrams(readable, onMessage) {
  const reader = readable.getReader();
  for (;;) {
    const { value, done } = await reader.read();
    if (done) {
      return;
    }
    onMessage(value);
  }
}

async function readStreams(streams, onMessage) {
  const reader = streams.getReader();
  for (;;) {
    const { value, done } = await reader.read();
    if (done) {
      return;
    }
    readMessages(value, onMessage).catch(() => {});
  }
}

async function readMessages(stream, onMessage) {
  const reader = stream.getReader();
  let left = new Uint8Array(0);
  for (;;) {
    const { value, done } = await reader.read();
    if (done) {
      return;
    }
    const bytes = new Uint8Array(left.length + value.length);
    bytes.set(left);
    bytes.set(value, left.length);
    left = bytes;
    while (left.length >= 4) {
      const end = 4 + new DataView(left.buffer, left.byteOffset).getUint32(0);
      if (left.length < end) {
        break;
      }
      onMessage(left.subarray(4, end));
      left = left.subarray(end);
    }
  }
}
