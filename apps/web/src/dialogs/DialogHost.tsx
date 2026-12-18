import { useUi } from "../state/ui";
import { DefineAssetDialog, RenameAssetDialog } from "./BrushDialogs";
import { AccountDialog } from "./AccountDialog";
import { CanvasSizeDialog, ConfirmCloseDialog, ExportDialog, ImageSizeDialog, NewDocumentDialog, ProjectsDialog, RotateArbitraryDialog, ColorSpaceDialog } from "./DocumentDialogs";
import { AdjustmentDialog, ColorPickerDialog, ColorRangeDialog, DisplaceDialog, FillDialog, FilterDialog, LayerPropertiesDialog, LayerStyleDialog, ModifySelectionDialog, SmartFiltersDialog, StrokeDialog } from "./EffectDialogs";
import { AboutDialog, NewWorkspaceDialog, PreferencesDialog, ShortcutsDialog } from "./MiscDialogs";
import { ChannelOptionsDialog, LoadSelectionDialog, SaveSelectionDialog } from "./ChannelDialogs";
import { SelectAndMaskDialog } from "./SelectAndMaskDialog";
import { ApplyImageDialog, CalculationsDialog, TrimDialog } from "./ImageDialogs";
import { ColorTableDialog, DuotoneDialog, GrayscaleDialog, IndexedColorDialog } from "./ModeDialogs";
import { ProofSetupDialog } from "./ProofDialogs";
import { LayerCompDialog } from "./LayerCompDialog";
import { ExportArtboardsDialog, NewArtboardDialog } from "./ArtboardDialogs";
import { FillPathDialog, MakeSelectionDialog, MakeWorkPathDialog, SavePathDialog, StrokePathDialog } from "./PathDialogs";
import { EqualizeDialog, MatchColorDialog } from "./ToneDialogs";
import { CameraRawDialog } from "./CameraRawDialog";
import { ActionOptionsDialog, ActionStopDialog, BatchDialog, DeleteActionDialog, InsertStopDialog, NewActionDialog, NewActionSetDialog } from "./ActionDialogs";
import { WarpTextDialog } from "./WarpTextDialog";
import { ContentAwareScaleDialog } from "./WarpDialogs";
import { AutoAlignDialog, AutoBlendDialog, FocusStackDialog, MergeHdrDialog, PhotomergeDialog } from "./MergeDialogs";

/** Renders the single open dialog. Keyed so each opening starts fresh. */
export function DialogHost() {
  const d = useUi((s) => s.dialog);
  if (!d) return null;
  const key = JSON.stringify(d);
  switch (d.kind) {
    case "new-document":
      return <NewDocumentDialog key={key} />;
    case "image-size":
      return <ImageSizeDialog key={key} />;
    case "canvas-size":
      return <CanvasSizeDialog key={key} />;
    case "apply-image":
      return <ApplyImageDialog key={key} />;
    case "calculations":
      return <CalculationsDialog key={key} />;
    case "trim":
      return <TrimDialog key={key} />;
    case "grayscale":
      return <GrayscaleDialog key={key} />;
    case "indexed-color":
      return <IndexedColorDialog key={key} />;
    case "duotone":
      return <DuotoneDialog key={key} />;
    case "color-table":
      return <ColorTableDialog key={key} />;
    case "proof-setup":
      return <ProofSetupDialog key={key} />;
    case "rotate-arbitrary":
      return <RotateArbitraryDialog key={key} />;
    case "color-space":
      return <ColorSpaceDialog key={key} />;
    case "export":
      return <ExportDialog key={key} />;
    case "filter":
      return d.filter === "match-color" ? <MatchColorDialog key={key} initial={d.initial} /> : <FilterDialog key={key} filter={d.filter} initial={d.initial} />;
    case "adjustment":
      return <AdjustmentDialog key={key} adjustment={d.adjustment} asLayer={d.asLayer} initial={d.initial} />;
    case "layer-style":
      return <LayerStyleDialog key={key} layer={d.layer} />;
    case "modify-selection":
      return <ModifySelectionDialog key={key} op={d.op} />;
    case "color-range":
      return <ColorRangeDialog key={key} />;
    case "equalize":
      return <EqualizeDialog key={key} />;
    case "fill":
      return <FillDialog key={key} initial={d.contents} />;
    case "stroke":
      return <StrokeDialog key={key} />;
    case "save-path":
      return <SavePathDialog key={key} path={d.path} />;
    case "fill-path":
      return <FillPathDialog key={key} />;
    case "stroke-path":
      return <StrokePathDialog key={key} />;
    case "make-selection":
      return <MakeSelectionDialog key={key} />;
    case "make-work-path":
      return <MakeWorkPathDialog key={key} />;
    case "layer-comp":
      return <LayerCompDialog key={key} comp={d.comp} />;
    case "new-artboard":
      return <NewArtboardDialog key={key} fromLayers={d.fromLayers} />;
    case "export-artboards":
      return <ExportArtboardsDialog key={key} />;
    case "color-picker":
      return <ColorPickerDialog key={key} target={d.target} />;
    case "projects":
      return <ProjectsDialog key={key} />;
    case "shortcuts":
      return <ShortcutsDialog key={key} />;
    case "about":
      return <AboutDialog key={key} />;
    case "preferences":
      return <PreferencesDialog key={key} />;
    case "account":
      return <AccountDialog key={key} token={d.token} />;
    case "layer-properties":
      return <LayerPropertiesDialog key={key} layer={d.layer} />;
    case "smart-filters":
      return <SmartFiltersDialog key={key} layer={d.layer} />;
    case "displace":
      return <DisplaceDialog key={key} />;
    case "confirm-close":
      return <ConfirmCloseDialog key={key} doc={d.doc} />;
    case "save-selection":
      return <SaveSelectionDialog key={key} />;
    case "select-and-mask":
      return <SelectAndMaskDialog key={key} />;
    case "camera-raw":
      return <CameraRawDialog key={key} />;
    case "load-selection":
      return <LoadSelectionDialog key={key} channel={d.channel} />;
    case "channel-options":
      return <ChannelOptionsDialog key={key} channel={d.channel} />;
    case "new-action":
      return <NewActionDialog key={key} set={d.set} />;
    case "new-action-set":
      return <NewActionSetDialog key={key} />;
    case "action-options":
      return <ActionOptionsDialog key={key} set={d.set} action={d.action} />;
    case "delete-action":
      return <DeleteActionDialog key={key} set={d.set} action={d.action} />;
    case "insert-stop":
      return <InsertStopDialog key={key} set={d.set} action={d.action} after={d.after} />;
    case "action-stop":
      return <ActionStopDialog key={key} message={d.message} allowContinue={d.allowContinue} />;
    case "batch":
      return <BatchDialog key={key} />;
    case "define-asset":
      return <DefineAssetDialog key={key} kind={d.asset} />;
    case "rename-asset":
      return <RenameAssetDialog key={key} kind={d.asset} id={d.id} />;
    case "warp-text":
      return <WarpTextDialog key={key} layer={d.layer} />;
    case "content-aware-scale":
      return <ContentAwareScaleDialog key={key} />;
    case "new-workspace":
      return <NewWorkspaceDialog key={key} />;
    case "auto-align":
      return <AutoAlignDialog key={key} />;
    case "auto-blend":
      return <AutoBlendDialog key={key} />;
    case "photomerge":
      return <PhotomergeDialog key={key} />;
    case "focus-stack":
      return <FocusStackDialog key={key} />;
    case "merge-hdr":
      return <MergeHdrDialog key={key} />;
  }
}
