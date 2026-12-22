// JSON-RPC 2.0 client for rigd over one WebSocket. The first message is
// `auth`; after that, calls are matched to replies by id and notifications
// go to subscribers. See docs/PRD.md » Protocol and API.

import type { Methods, Notifications } from "../proto/methods";
import type { RpcError } from "../proto/RpcError";
import { decodeFrame, type Frame } from "./frame";

export class RpcCallError extends Error {
  readonly code: number;
  constructor(method: string, error: RpcError) {
    super(`${method}: ${error.message}`);
    this.code = error.code;
  }
}

/** An error for people to read, without the `worktree.list: ` method prefix. */
export function errorText(e: unknown): string {
  const text = e instanceof Error ? e.message : String(e);
  return e instanceof RpcCallError ? text.replace(/^[a-z_]+(\.[a-z_]+)+: /, "") : text;
}

type Pending = {
  method: string;
  resolve: (value: unknown) => void;
  reject: (error: Error) => void;
};

type Listener = (params: never) => void;

export class RigClient {
  private nextId = 1;
  private pending = new Map<number, Pending>();
  private listeners = new Map<string, Set<Listener>>();
  private closeListeners = new Set<(reason: string) => void>();
  private frameListeners = new Map<number, (frame: Frame) => void>();
  private closed = false;

  private constructor(private socket: WebSocket) {
    socket.binaryType = "arraybuffer";
    socket.addEventListener("message", (event) => this.receive(event.data));
    socket.addEventListener("close", (event) =>
      this.shutDown(event.reason || `connection closed (${event.code})`),
    );
  }

  /** Opens the socket and authenticates; rejects if rigd refuses. */
  static connect(url: string, token: string): Promise<RigClient> {
    return new Promise((resolve, reject) => {
      const socket = new WebSocket(url);
      const fail = () => reject(new Error(`cannot reach rigd at ${url}`));
      socket.addEventListener("error", fail, { once: true });
      socket.addEventListener(
        "open",
        () => {
          socket.removeEventListener("error", fail);
          const client = new RigClient(socket);
          client.call("auth", { token }).then(
            () => resolve(client),
            (error: Error) => {
              client.close();
              reject(error);
            },
          );
        },
        { once: true },
      );
    });
  }

  call<M extends keyof Methods>(
    method: M,
    params: Methods[M]["params"],
  ): Promise<Methods[M]["result"]> {
    if (this.closed) {
      return Promise.reject(new Error("not connected to rigd"));
    }
    const id = this.nextId++;
    const message = JSON.stringify({ jsonrpc: "2.0", id, method, params });
    return new Promise((resolve, reject) => {
      this.pending.set(id, {
        method,
        resolve: resolve as (value: unknown) => void,
        reject,
      });
      this.socket.send(message);
    });
  }

  /** Calls `listener` for each `method` notification; returns an unsubscribe. */
  on<N extends keyof Notifications>(
    method: N,
    listener: (params: Notifications[N]) => void,
  ): () => void {
    let set = this.listeners.get(method);
    if (!set) {
      set = new Set();
      this.listeners.set(method, set);
    }
    set.add(listener as Listener);
    return () => set.delete(listener as Listener);
  }

  /** Calls `listener` for each binary frame of `stream`; returns an unsubscribe. */
  onFrame(stream: number, listener: (frame: Frame) => void): () => void {
    this.frameListeners.set(stream, listener);
    return () => {
      if (this.frameListeners.get(stream) === listener) this.frameListeners.delete(stream);
    };
  }

  onClose(listener: (reason: string) => void): () => void {
    this.closeListeners.add(listener);
    return () => this.closeListeners.delete(listener);
  }

  close() {
    this.socket.close();
    this.shutDown("closed");
  }

  private receive(data: unknown) {
    if (data instanceof ArrayBuffer) {
      const frame = decodeFrame(data);
      if (frame) this.frameListeners.get(frame.stream)?.(frame);
      return;
    }
    if (typeof data !== "string") {
      return;
    }
    let message: {
      id?: number | string | null;
      method?: string;
      params?: unknown;
      result?: unknown;
      error?: RpcError;
    };
    try {
      message = JSON.parse(data);
    } catch {
      return;
    }
    if (message.method !== undefined && message.id === undefined) {
      for (const listener of this.listeners.get(message.method) ?? []) {
        (listener as (params: unknown) => void)(message.params);
      }
      return;
    }
    if (typeof message.id !== "number") {
      return;
    }
    const pending = this.pending.get(message.id);
    if (!pending) {
      return;
    }
    this.pending.delete(message.id);
    if (message.error) {
      pending.reject(new RpcCallError(pending.method, message.error));
    } else {
      pending.resolve(message.result ?? null);
    }
  }

  private shutDown(reason: string) {
    if (this.closed) {
      return;
    }
    this.closed = true;
    for (const { reject } of this.pending.values()) {
      reject(new Error(reason));
    }
    this.pending.clear();
    for (const listener of this.closeListeners) {
      listener(reason);
    }
  }
}
