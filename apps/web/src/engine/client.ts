// UI-thread client for the engine worker.

import {
  EngineError,
  isEvent,
  type Args,
  type EventMessage,
  type Op,
  type RequestMessage,
  type Result,
  type WorkerMessage,
} from "@rasterveil/wasm-bridge";

type Pending = { resolve: (v: unknown) => void; reject: (e: unknown) => void };

export class EngineClient {
  private readonly worker: Worker;
  private seq = 0;
  private readonly pending = new Map<number, Pending>();
  private readonly listeners = new Set<(e: EventMessage) => void>();
  private dead: string | null = null;

  constructor() {
    this.worker = new Worker(new URL("./worker.ts", import.meta.url), { type: "module", name: "rasterveil-engine" });
    this.worker.onmessage = (ev: MessageEvent<WorkerMessage>) => this.receive(ev.data);
    this.worker.onerror = (ev) => this.fail(ev.message || "The engine worker failed to start.");
    this.worker.onmessageerror = () => this.fail("The engine worker sent an unreadable message.");
  }

  call<K extends Op>(op: K, args: Args<K>, transfer: Transferable[] = []): Promise<Result<K>> {
    if (this.dead) return Promise.reject(new EngineError({ code: "engine_crashed", message: this.dead }));
    const id = ++this.seq;
    const msg: RequestMessage<K> = { id, op, args };
    return new Promise<Result<K>>((resolve, reject) => {
      this.pending.set(id, { resolve: resolve as (v: unknown) => void, reject });
      this.worker.postMessage(msg, transfer);
    });
  }

  on(fn: (e: EventMessage) => void): () => void {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  }

  get crashed(): boolean {
    return this.dead !== null;
  }

  private receive(m: WorkerMessage): void {
    if (isEvent(m)) {
      if (m.event === "fatal") this.dead = m.message;
      for (const l of this.listeners) l(m);
      return;
    }
    const p = this.pending.get(m.id);
    if (!p) return;
    this.pending.delete(m.id);
    if (m.ok) p.resolve(m.result);
    else p.reject(new EngineError(m.error));
  }

  private fail(message: string): void {
    this.dead = message;
    for (const p of this.pending.values()) p.reject(new EngineError({ code: "engine_crashed", message }));
    this.pending.clear();
    for (const l of this.listeners) l({ event: "fatal", message });
  }
}

let instance: EngineClient | null = null;

export function engine(): EngineClient {
  instance ??= new EngineClient();
  return instance;
}

/** GPU memory budget for the WebGPU renderer's buffers. */
export function gpuBudget(): number {
  const gb = (navigator as Navigator & { deviceMemory?: number }).deviceMemory ?? 4;
  return (gb <= 2 ? 192 : 384) * 1024 ** 2;
}

/** Memory budget for the engine: a conservative share of device memory. */
export function memoryBudget(overrideMiB?: number | null): number {
  if (overrideMiB) return Math.min(overrideMiB, 3072) * 1024 ** 2;
  const gb = (navigator as Navigator & { deviceMemory?: number }).deviceMemory ?? 4;
  // wasm32 linear memory is limited to 4 GiB; leave headroom for buffers.
  return Math.min(gb * 0.35, 2.5) * 1024 ** 3;
}
