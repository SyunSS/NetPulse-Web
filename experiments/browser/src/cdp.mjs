export class CdpConnection {
  #ws;
  #nextId = 1;
  #pending = new Map();
  #eventListeners = new Set();
  #closeListeners = new Set();
  #closed = false;
  #closeDetail = null;

  static async connect(url) {
    const connection = new CdpConnection(url);
    await connection.#open();
    return connection;
  }

  constructor(url) {
    this.url = url;
  }

  async #open() {
    this.#ws = new WebSocket(this.url);
    await new Promise((resolve, reject) => {
      const onOpen = () => {
        cleanup();
        resolve();
      };
      const onError = (event) => {
        cleanup();
        reject(new Error(`CDP WebSocket error: ${event.message ?? 'unknown'}`));
      };
      const cleanup = () => {
        this.#ws.removeEventListener('open', onOpen);
        this.#ws.removeEventListener('error', onError);
      };
      this.#ws.addEventListener('open', onOpen, { once: true });
      this.#ws.addEventListener('error', onError, { once: true });
    });
    this.#ws.addEventListener('message', (event) => {
      const text = typeof event.data === 'string' ? event.data : Buffer.from(event.data).toString('utf8');
      this.#dispatch(JSON.parse(text));
    });
    this.#ws.addEventListener('close', (event) => {
      this.#closed = true;
      this.#closeDetail = { code: event.code, reason: event.reason, wasClean: event.wasClean };
      const error = new Error(`CDP connection closed: code=${event.code} reason=${event.reason}`);
      for (const pending of this.#pending.values()) pending.reject(error);
      this.#pending.clear();
      for (const listener of this.#closeListeners) listener(this.#closeDetail);
    });
  }

  #dispatch(message) {
    if (message.id !== undefined) {
      const pending = this.#pending.get(message.id);
      if (!pending) return;
      this.#pending.delete(message.id);
      if (message.error) {
        pending.reject(new Error(`CDP ${pending.method} failed: ${message.error.message} (${message.error.code})`));
      } else {
        pending.resolve(message.result ?? {});
      }
      return;
    }
    for (const listener of this.#eventListeners) listener(message);
  }

  onEvent(listener) {
    this.#eventListeners.add(listener);
    return () => this.#eventListeners.delete(listener);
  }

  onClose(listener) {
    this.#closeListeners.add(listener);
    return () => this.#closeListeners.delete(listener);
  }

  send(method, params = {}, sessionId = undefined) {
    if (this.#closed) {
      return Promise.reject(new Error(`CDP connection closed before sending ${method}`));
    }
    const id = this.#nextId++;
    const payload = { id, method, params };
    if (sessionId) payload.sessionId = sessionId;
    return new Promise((resolve, reject) => {
      this.#pending.set(id, { method, resolve, reject });
      this.#ws.send(JSON.stringify(payload));
    });
  }

  close() {
    if (this.#closed) return;
    try {
      this.#ws.close();
    } catch {}
  }

  get closed() {
    return this.#closed;
  }

  get closeDetail() {
    return this.#closeDetail;
  }
}
