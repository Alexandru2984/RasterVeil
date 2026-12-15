import { newId, type ActionSet, type CommandStep, type RecordedCommand } from "./steps";

function step(label: string, ...commands: RecordedCommand[]): CommandStep {
  return { kind: "command", id: newId(), label, enabled: true, dialog: false, commands };
}

const active = { $layer: "active" };

/** The actions every new installation starts with (a fresh copy per call). */
export function DEFAULT_SETS(): ActionSet[] {
  const dup = step("Duplicate Layer", { cmd: "duplicate-layers", ids: [{ $layer: "selected" }] });
  const copy = { $layer: "created", step: dup.id, index: 0 };
  return [
    {
      id: newId(),
      name: "Default Actions",
      actions: [
        {
          id: newId(),
          name: "Soft Glow (layer)",
          steps: [
            dup,
            step("Gaussian Blur", { cmd: "apply-filter", id: copy, target: "pixels", filter: { type: "gaussian-blur", radius: 12 } }),
            step("Layer Properties", { cmd: "set-layer-props", id: copy, props: { blend_mode: "soft-light", opacity: 0.6 } }),
          ],
        },
        {
          id: newId(),
          name: "Sepia Toning (adjustment layers)",
          steps: [
            step("New Black & White Layer", {
              cmd: "add-adjustment-layer",
              above: active,
              adjustment: { type: "black-white", weights: { reds: 0.4, yellows: 0.6, greens: 0.4, cyans: 0.6, blues: 0.2, magentas: 0.8 }, tint: null },
            }),
            step("New Photo Filter Layer", { cmd: "add-adjustment-layer", above: active, adjustment: { type: "photo-filter", color: [0.67, 0.48, 0.2], density: 0.6, preserve_luminosity: true } }),
          ],
        },
        {
          id: newId(),
          name: "Flatten and Sharpen",
          steps: [
            step("Flatten Image", { cmd: "flatten", matte: { r: 1, g: 1, b: 1, a: 1 } }),
            step("Unsharp Mask", { cmd: "apply-filter", id: active, target: "pixels", filter: { type: "unsharp-mask", amount: 0.8, radius: 1.5, threshold: 0 } }),
          ],
        },
      ],
    },
  ];
}
