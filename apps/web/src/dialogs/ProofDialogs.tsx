// View ▸ Proof Setup: the CMYK profile of proofs, readouts and CMYK
// exports, loaded by the user (none is built in), and the intent.

import { pickFiles } from "../menus/files";
import { clearProofProfile, INTENTS, loadProofProfile, setProofIntent, useProof } from "../state/proof";
import { useUi } from "../state/ui";
import { Button, Dialog, Field, Select } from "../ui/controls";

export function ProofSetupDialog() {
  const close = useUi((s) => s.closeDialog);
  const profile = useProof((s) => s.profile);
  const intent = useProof((s) => s.intent);
  const load = () =>
    pickFiles({ accept: ".icc,.icm" }, ([f]) => {
      if (f) void loadProofProfile(f);
    });
  return (
    <Dialog
      open
      onClose={close}
      title="Proof Setup"
      footer={
        <Button variant="primary" onClick={close}>
          Done
        </Button>
      }
    >
      <div className="grid gap-3">
        <Field label="Device to Simulate">
          <span className="truncate text-xs text-fg" title={profile?.file}>
            {profile ? profile.description : "No CMYK profile"}
          </span>
        </Field>
        <div className="flex gap-2">
          <Button onClick={load}>{profile ? "Replace Profile…" : "Load Profile…"}</Button>
          {profile && <Button onClick={() => void clearProofProfile()}>Remove</Button>}
        </div>
        <Field label="Rendering Intent">
          <Select ariaLabel="Rendering Intent" value={intent} onChange={(v) => void setProofIntent(v)} options={INTENTS} />
        </Field>
        <p className="text-[11px] text-muted">
          Load the ICC profile of the press or printer (from the print provider or the printer's maker). View ▸ Proof Colors shows the image as it prints, Gamut Warning marks colors it cannot print,
          the Info panel reads CMYK values, and TIFF and PSD exports can be CMYK. No profile is built in; the profile stays in this browser.
        </p>
      </div>
    </Dialog>
  );
}
