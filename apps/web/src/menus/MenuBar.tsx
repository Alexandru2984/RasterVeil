import * as Menubar from "@radix-ui/react-menubar";
import { Check, ChevronRight } from "lucide-react";
import type { ReactNode } from "react";
import { activeDoc, activeLayer, isPlaneTarget, useDocs } from "../state/docs";
import { BUILTIN_WORKSPACE_NAMES, usePresets } from "../state/presets";
import { useUi } from "../state/ui";
import { ACTIONS, effectiveShortcut, isEnabled, runAction, shortcutLabel, type Action, type ActionId } from "./actions";
import { ADJUSTMENTS, FILTER_GROUPS, FILTERS, SHADOWS_HIGHLIGHTS } from "./catalog";

type Entry =
  | ActionId
  | "-"
  | { label: string; items: Entry[] }
  | { label: string; run: () => void; enabled?: () => boolean; checked?: () => boolean; shortcut?: string };

const itemClass =
  "relative flex h-6 cursor-default select-none items-center rounded-sm pl-6 pr-2 text-xs text-fg outline-none data-[disabled]:text-muted/60 data-[highlighted]:bg-accent data-[highlighted]:text-white";
const contentClass = "z-50 min-w-[14rem] rounded-md border border-line bg-panel p-1 shadow-xl";

const pixelLayer = () => {
  const d = activeDoc();
  if (!d || d.info.session !== "none") return false;
  if (isPlaneTarget(d.target)) return true;
  const l = activeLayer(d.info);
  return !!l && (l.kind === "raster" || l.kind === "smart-object");
};

const adjustmentItems = (asLayer: boolean): Entry[] => [
  ...ADJUSTMENTS.map(
    (a): Entry => ({
      label: `${a.label}…`,
      enabled: asLayer ? () => activeDoc()?.info.session === "none" : pixelLayer,
      run: () => useUi.getState().openDialog({ kind: "adjustment", adjustment: a.type, asLayer }),
    }),
  ),
  ...(asLayer
    ? []
    : [
        "-" as const,
        { label: `${SHADOWS_HIGHLIGHTS.label}…`, enabled: pixelLayer, run: () => useUi.getState().openDialog({ kind: "filter", filter: SHADOWS_HIGHLIGHTS.type }) },
        "image.hdr-toning" as const,
        "-" as const,
        "image.desaturate" as const,
        "image.match-color" as const,
        "image.replace-color" as const,
        "image.equalize" as const,
      ]),
];

const filterItems: Entry[] = [
  "filter.camera-raw",
  "-",
  ...FILTER_GROUPS.map(
    (g): Entry => ({
      label: g,
      items: [
        ...FILTERS.filter((f) => f.group === g).map((f): Entry => ({ label: `${f.label}…`, enabled: pixelLayer, run: () => useUi.getState().openDialog({ kind: "filter", filter: f.type }) })),
        ...(g === "Distort" ? ["filter.displace" as const] : []),
      ],
    }),
  ),
  "-",
  "filter.liquify",
  "filter.repair",
];

const MENUS: { label: string; items: Entry[] }[] = [
  { label: "File", items: ["file.new", "file.open", { label: "Open Sample", items: ["file.sample-tone", "file.sample-poster", "file.sample-panorama", "file.sample-hdr"] }, "file.projects", "-", "file.import-layer", "file.place", "-", "file.save", "file.save-file", "file.save-cloud", "file.save-cloud-new", "file.export", "file.export-artboards", "-", { label: "Automate", items: ["file.batch", "-", "file.photomerge", "file.focus-stack", "file.merge-hdr"] }, "-", "file.duplicate", "file.close"] },
  {
    label: "Edit",
    items: [
      "edit.undo",
      "edit.redo",
      "-",
      "edit.cut",
      "edit.copy",
      "edit.copy-merged",
      "edit.paste",
      "edit.paste-new",
      "edit.clear",
      "-",
      "edit.fill",
      "edit.content-aware-fill",
      "edit.fill-fg",
      "edit.fill-bg",
      "edit.stroke",
      "-",
      "edit.content-aware-scale",
      "edit.puppet-warp",
      "edit.perspective-warp",
      "edit.free-transform",
      { label: "Transform", items: ["edit.flip-h", "edit.flip-v"] },
      "edit.auto-align",
      "edit.auto-blend",
      "-",
      "edit.define-brush",
      "edit.define-pattern",
      "-",
      "edit.history-clear",
      "edit.shortcuts",
      "edit.preferences",
    ],
  },
  {
    label: "Image",
    items: [
      { label: "Mode", items: ["image.mode-grayscale", "image.mode-duotone", "image.mode-indexed", "image.mode-rgb", "image.mode-cmyk", "image.mode-lab", "-", "image.depth-8", "image.depth-16", "image.depth-32", "-", "image.color-table"] },
      "image.color-space",
      { label: "Adjustments", items: adjustmentItems(false) },
      "-",
      "image.auto-tone",
      "image.auto-contrast",
      "image.auto-color",
      "-",
      "image.size",
      "image.canvas-size",
      { label: "Image Rotation", items: ["image.rotate-180", "image.rotate-cw", "image.rotate-ccw", "image.rotate-arbitrary", "-", "image.flip-h", "image.flip-v"] },
      "image.crop-selection",
      "image.trim",
      "image.reveal-all",
      "-",
      "image.apply-image",
      "image.calculations",
    ],
  },
  {
    label: "Layer",
    items: [
      { label: "New", items: ["layer.new", "layer.new-group", "layer.new-artboard", "-", "layer.artboard-from-layers", "layer.via-copy", "layer.via-cut"] },
      "layer.duplicate",
      "layer.delete",
      "layer.properties",
      "layer.style",
      "-",
      { label: "New Fill Layer", items: ["layer.fill-solid", "layer.fill-gradient"] },
      { label: "New Adjustment Layer", items: adjustmentItems(true) },
      { label: "Layer Mask", items: ["layer.mask-reveal", "layer.mask-hide", "layer.mask-reveal-sel", "layer.mask-hide-sel", "layer.mask-transparency", "-", "layer.mask-delete", "layer.mask-apply", "layer.mask-toggle"] },
      { label: "Vector Mask", items: ["layer.vmask-reveal", "layer.vmask-hide", "layer.vmask-path", "-", "layer.vmask-delete", "layer.vmask-toggle"] },
      "layer.clip",
      "-",
      { label: "Smart Objects", items: ["layer.smart-convert", "layer.smart-filters"] },
      "layer.rasterize",
      "layer.rasterize-vmask",
      "-",
      "layer.group",
      "layer.ungroup",
      "layer.convert-artboard",
      "layer.convert-group",
      { label: "Arrange", items: ["layer.front", "layer.forward", "layer.backward", "layer.back"] },
      { label: "Align", items: ["layer.align-top", "layer.align-vcenter", "layer.align-bottom", "-", "layer.align-left", "layer.align-hcenter", "layer.align-right"] },
      {
        label: "Distribute",
        items: ["layer.distribute-top", "layer.distribute-vcenter", "layer.distribute-bottom", "-", "layer.distribute-left", "layer.distribute-hcenter", "layer.distribute-right", "-", "layer.distribute-hspace", "layer.distribute-vspace"],
      },
      "-",
      "layer.merge-down",
      "layer.merge-visible",
      "layer.stamp-visible",
      "layer.flatten",
    ],
  },
  {
    label: "Type",
    items: [
      { label: "Panels", items: ["window.character", "window.paragraph"] },
      "-",
      "type.warp",
      "type.to-paragraph",
      "type.to-point",
      "-",
      "type.on-path",
      "type.release-path",
      "-",
      "type.work-path",
      "type.to-shape",
      "type.rasterize",
      "-",
      "type.load-font",
    ],
  },
  {
    label: "Select",
    items: [
      "select.all",
      "select.deselect",
      "select.reselect",
      "select.inverse",
      "-",
      "select.color-range",
      "select.select-and-mask",
      { label: "Modify", items: ["select.border", "select.smooth", "select.expand", "select.contract", "select.feather"] },
      "-",
      "select.quick-mask",
      "-",
      "select.load",
      "select.save",
      "select.load-transparency",
      "select.load-mask",
    ],
  },
  { label: "Filter", items: filterItems },
  {
    label: "View",
    items: ["view.proof-setup", "view.proof-colors", "view.gamut-warning", "-", "view.zoom-in", "view.zoom-out", "view.fit", "view.actual", "view.200", "-", "view.rotate-cw", "view.rotate-ccw", "view.rotate-reset", "-", "view.rulers", "view.guides", "view.selection-edges", "view.clear-guides"],
  },
  { label: "Window", items: ["window.actions", "window.brush-settings", "window.brushes", "window.character", "window.paragraph", "window.layers", "window.channels", "window.layer-comps", "window.paths", "window.properties", "window.history", "window.color", "window.navigator", "window.histogram", "window.info", "window.timeline"] },
  { label: "Help", items: ["help.shortcuts", "help.account", "-", "help.about"] },
];

function workspaceMenu(activeWorkspace: string, customNames: string[]): Entry {
  const apply = (name: string): Entry => ({
    label: name,
    checked: () => activeWorkspace === name,
    run: () => usePresets.getState().applyWorkspace(name),
  });
  const items: Entry[] = [
    ...BUILTIN_WORKSPACE_NAMES.map(apply),
    ...(customNames.length ? (["-" as const, ...customNames.map(apply)] as Entry[]) : []),
    "-",
    { label: `Reset ${activeWorkspace}`, run: () => usePresets.getState().resetActiveWorkspace() },
    "workspace.new",
    ...(customNames.length
      ? ([
          {
            label: "Delete Workspace",
            items: customNames.map((name): Entry => ({ label: `Delete ${name}`, run: () => usePresets.getState().deleteWorkspace(name) })),
          },
        ] as Entry[])
      : []),
  ];
  return { label: "Workspace", items };
}

function Item({ entry, overrides }: { entry: Entry; overrides: Record<string, string | null> }): ReactNode {
  if (entry === "-") return <Menubar.Separator className="my-1 h-px bg-line" />;
  if (typeof entry === "string") {
    const a: Action = ACTIONS[entry];
    const checked = a.checked?.();
    const sc = effectiveShortcut(entry, overrides);
    return (
      <Menubar.Item className={itemClass} disabled={!isEnabled(entry)} onSelect={() => runAction(entry)}>
        {checked && <Check size={12} className="absolute left-1.5" />}
        <span className="flex-1">{a.label}</span>
        {sc && <span className="ml-6 text-[11px] text-muted">{shortcutLabel(sc)}</span>}
      </Menubar.Item>
    );
  }
  if ("items" in entry) {
    return (
      <Menubar.Sub>
        <Menubar.SubTrigger className={itemClass + " data-[state=open]:bg-hover"}>
          <span className="flex-1">{entry.label}</span>
          <ChevronRight size={12} />
        </Menubar.SubTrigger>
        <Menubar.Portal>
          <Menubar.SubContent className={contentClass + " max-h-[80vh] overflow-y-auto"} sideOffset={2} alignOffset={-4}>
            {entry.items.map((e, i) => (
              <Item key={i} entry={e} overrides={overrides} />
            ))}
          </Menubar.SubContent>
        </Menubar.Portal>
      </Menubar.Sub>
    );
  }
  const enabled = entry.enabled ? entry.enabled() : true;
  const checked = entry.checked?.();
  return (
    <Menubar.Item className={itemClass} disabled={!enabled} onSelect={() => entry.run()}>
      {checked && <Check size={12} className="absolute left-1.5" />}
      <span className="flex-1">{entry.label}</span>
      {entry.shortcut && <span className="ml-6 text-[11px] text-muted">{shortcutLabel(entry.shortcut)}</span>}
    </Menubar.Item>
  );
}

export function MenuBar() {
  // Re-render when document state, panels, shortcuts or workspaces change so menu items stay fresh.
  useDocs((s) => (s.active !== null ? s.docs[s.active]?.info : null));
  useUi((s) => s.panels);
  const overrides = usePresets((s) => s.shortcuts);
  const activeWorkspace = usePresets((s) => s.activeWorkspace);
  const customWorkspaces = usePresets((s) => s.customWorkspaces);
  const customNames = Object.keys(customWorkspaces);
  const menus = MENUS.map((m) =>
    m.label === "Window"
      ? {
          ...m,
          items: [
            workspaceMenu(activeWorkspace, customNames),
            "-" as const,
            "window.actions" as const,
            "window.brush-settings" as const,
            "window.brushes" as const,
            "window.character" as const,
            "window.paragraph" as const,
            "-" as const,
            "window.color" as const,
            "window.swatches" as const,
            "window.gradients" as const,
            "window.patterns" as const,
            "window.styles" as const,
            "-" as const,
            "window.layers" as const,
            "window.channels" as const,
            "window.layer-comps" as const,
            "window.paths" as const,
            "window.properties" as const,
            "window.history" as const,
            "window.navigator" as const,
            "window.histogram" as const,
            "window.info" as const,
            "-" as const,
            "window.timeline" as const,
          ],
        }
      : m,
  );
  return (
    <Menubar.Root className="flex h-8 items-center gap-0.5 px-1">
      {menus.map((m) => (
        <Menubar.Menu key={m.label}>
          <Menubar.Trigger className="h-6 rounded px-2.5 text-xs text-fg outline-none data-[highlighted]:bg-hover data-[state=open]:bg-hover">{m.label}</Menubar.Trigger>
          <Menubar.Portal>
            <Menubar.Content className={contentClass} align="start" sideOffset={4}>
              {m.items.map((e, i) => (
                <Item key={i} entry={e} overrides={overrides} />
              ))}
            </Menubar.Content>
          </Menubar.Portal>
        </Menubar.Menu>
      ))}
    </Menubar.Root>
  );
}
