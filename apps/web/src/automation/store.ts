import { create } from "zustand";
import { createJSONStorage, persist } from "zustand/middleware";
import { notifyError } from "../state/ui";
import { DEFAULT_SETS } from "./defaults";
import { copyAction, newId, type Action, type ActionSet, type Step } from "./steps";

/** The item selected in the Actions panel. */
export interface ActionsSelection {
  set: string;
  action: string | null;
  step: string | null;
}

interface ActionsState {
  sets: ActionSet[];
  /** Record brush strokes, Quick Selection and Liquify as steps. */
  allowToolRecording: boolean;
  selection: ActionsSelection | null;
  /** The action steps are being recorded into, and where they go. */
  recording: { set: string; action: string; after: string | null } | null;
  /** The action and step playing. */
  playing: { set: string; action: string; step: string | null } | null;
  select: (s: ActionsSelection | null) => void;
  addSet: (name: string) => string;
  addAction: (set: string, name: string) => string;
  rename: (set: string, action: string | null, name: string) => void;
  duplicate: (set: string, action: string) => void;
  remove: (set: string, action: string | null, step: string | null) => void;
  moveStep: (set: string, action: string, step: string, delta: number) => void;
  patchStep: (set: string, action: string, step: string, patch: Partial<Step>) => void;
  /** Inserts after the step `after`, or at the end. */
  insertStep: (set: string, action: string, step: Step, after: string | null) => void;
  importSet: (set: ActionSet) => void;
  resetDefaults: () => void;
  setRecording: (r: ActionsState["recording"]) => void;
  setPlaying: (p: ActionsState["playing"]) => void;
  setAllowToolRecording: (v: boolean) => void;
}

let warned = false;

/** localStorage that reports a full quota once instead of throwing. */
const safeStorage: Pick<Storage, "getItem" | "setItem" | "removeItem"> = {
  getItem: (k) => localStorage.getItem(k),
  removeItem: (k) => localStorage.removeItem(k),
  setItem: (k, v) => {
    try {
      localStorage.setItem(k, v);
      warned = false;
    } catch {
      if (warned) return;
      warned = true;
      notifyError(new Error("Actions could not be saved in this browser: its storage is full. Delete long recorded brush strokes, or save the set to a file (Save Actions…)."));
    }
  },
};

function mapAction(sets: ActionSet[], set: string, action: string, f: (a: Action) => Action): ActionSet[] {
  return sets.map((s) => (s.id === set ? { ...s, actions: s.actions.map((a) => (a.id === action ? f(a) : a)) } : s));
}

export const useActions = create<ActionsState>()(
  persist(
    (set) => ({
      sets: DEFAULT_SETS(),
      allowToolRecording: false,
      selection: null,
      recording: null,
      playing: null,
      select: (selection) => set({ selection }),
      addSet: (name) => {
        const id = newId();
        set((s) => ({ sets: [...s.sets, { id, name, actions: [] }], selection: { set: id, action: null, step: null } }));
        return id;
      },
      addAction: (setId, name) => {
        const id = newId();
        set((s) => ({ sets: s.sets.map((x) => (x.id === setId ? { ...x, actions: [...x.actions, { id, name, steps: [] }] } : x)), selection: { set: setId, action: id, step: null } }));
        return id;
      },
      rename: (setId, action, name) =>
        set((s) => ({ sets: action === null ? s.sets.map((x) => (x.id === setId ? { ...x, name } : x)) : mapAction(s.sets, setId, action, (a) => ({ ...a, name })) })),
      duplicate: (setId, action) =>
        set((s) => ({
          sets: s.sets.map((x) => {
            if (x.id !== setId) return x;
            const i = x.actions.findIndex((a) => a.id === action);
            const a = x.actions[i];
            if (!a) return x;
            const actions = [...x.actions];
            actions.splice(i + 1, 0, copyAction(a, `${a.name} copy`));
            return { ...x, actions };
          }),
        })),
      remove: (setId, action, step) =>
        set((s) => {
          let sets: ActionSet[];
          if (action === null) sets = s.sets.filter((x) => x.id !== setId);
          else if (step === null) sets = s.sets.map((x) => (x.id === setId ? { ...x, actions: x.actions.filter((a) => a.id !== action) } : x));
          else sets = mapAction(s.sets, setId, action, (a) => ({ ...a, steps: a.steps.filter((st) => st.id !== step) }));
          // Select what contained the deleted item, as Photoshop does.
          const selection = action === null ? null : { set: setId, action: step === null ? null : action, step: null };
          return { sets, selection };
        }),
      moveStep: (setId, action, step, delta) =>
        set((s) => ({
          sets: mapAction(s.sets, setId, action, (a) => {
            const i = a.steps.findIndex((st) => st.id === step);
            const j = i + delta;
            if (i < 0 || j < 0 || j >= a.steps.length) return a;
            const steps = [...a.steps];
            const [x] = steps.splice(i, 1);
            if (x) steps.splice(j, 0, x);
            return { ...a, steps };
          }),
        })),
      patchStep: (setId, action, step, patch) => set((s) => ({ sets: mapAction(s.sets, setId, action, (a) => ({ ...a, steps: a.steps.map((st) => (st.id === step ? ({ ...st, ...patch } as Step) : st)) })) })),
      insertStep: (setId, action, step, after) =>
        set((s) => ({
          sets: mapAction(s.sets, setId, action, (a) => {
            const i = after === null ? a.steps.length : a.steps.findIndex((st) => st.id === after) + 1;
            const steps = [...a.steps];
            steps.splice(i <= 0 ? a.steps.length : i, 0, step);
            return { ...a, steps };
          }),
        })),
      importSet: (x) => set((s) => ({ sets: [...s.sets, x], selection: { set: x.id, action: null, step: null } })),
      resetDefaults: () => set((s) => ({ sets: [...DEFAULT_SETS(), ...s.sets.filter((x) => !x.name.startsWith("Default Actions"))], selection: null })),
      setRecording: (recording) => set({ recording }),
      setPlaying: (playing) => set({ playing }),
      setAllowToolRecording: (allowToolRecording) => set({ allowToolRecording }),
    }),
    {
      name: "rasterveil.actions",
      version: 1,
      storage: createJSONStorage(() => safeStorage),
      partialize: (s) => ({ sets: s.sets, allowToolRecording: s.allowToolRecording }),
    },
  ),
);

export function findAction(setId: string, action: string): Action | null {
  return useActions.getState().sets.find((s) => s.id === setId)?.actions.find((a) => a.id === action) ?? null;
}

