//! Typed editing commands accepted by [`crate::host::EngineHost::execute`].
//!
//! Commands are JSON objects tagged by `"cmd"` (kebab-case). Every command
//! validates its input; failures leave the document unchanged. The
//! TypeScript mirror lives in `packages/wasm-bridge/src/commands.ts`.

use engine_core::blend::BlendMode;
use engine_core::geom::{IRect, Point};
use engine_core::ids::LayerId;
use engine_core::pixel::{BitDepth, Rgba};
use engine_document::effects::LayerEffect;
use engine_document::layer::{
    FillContent, Locks, PathCmd, SmartFilter, StrokeStyle, TextPath, TextRun, TextStyle, TextWarp,
};
use engine_document::paths::VectorPath;
use engine_filters::resample::Filter as Resample;
use engine_filters::tonal::AutoOptions;
use engine_filters::{Adjustment, Filter, GradientFill};
use engine_selection::CombineMode;
use engine_tools::align_layers::AutoAlignOptions;
use engine_tools::blend_layers::{AutoBlendOptions, MergeHdrOptions, PhotomergeOptions};
use engine_tools::brush::{StrokeParams, StrokePoint};
use engine_tools::calc::{CalcOptions, CalcResult, SourceChannel, SourceSpec};
use engine_tools::canvas::{Anchor, Rotation, TrimBasis, TrimSides};
use engine_tools::channels::{ChannelProps, CompositeChannel};
use engine_tools::fill::{FillOptions, MagicEraseOptions, StrokeLocation};
use engine_tools::layers::NewMask;
use engine_tools::liquify::{LiquifyBrush, LiquifyTool};
use engine_tools::mode::ModeTarget;
use engine_tools::paths::VectorMaskProps;
use engine_tools::perspective_warp::PerspectiveWarpOptions;
use engine_tools::puppet::PuppetWarpOptions;
use engine_tools::refine::{QuickSelectOptions, RefineOptions};
use engine_tools::region::Target;
use engine_tools::retouch::{ContentAwareFill, ContentAwareMoveOptions};
use engine_tools::seam_carve::ContentAwareScaleOptions;
use engine_tools::select::{Modify, SelectShape};
use engine_vector::ShapeSpec;
use serde::{Deserialize, Deserializer};

/// A path to work on: one of the Paths panel, a layer's vector mask or
/// shape, or the path itself.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PathRef {
    Doc(u32),
    VectorMask(LayerId),
    Shape(LayerId),
    Inline(VectorPath),
}

/// What a new vector mask shows.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VectorMaskSpec {
    RevealAll,
    HideAll,
    Path(PathRef),
}

/// A source of Apply Image or Calculations: a layer (or the merged image)
/// and channel of an open document of the same size.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct ImageSource {
    /// The document; `None` for the target document.
    #[serde(default)]
    pub doc: Option<u32>,
    #[serde(default)]
    pub layer: Option<LayerId>,
    pub channel: SourceChannel,
    #[serde(default)]
    pub invert: bool,
}

impl ImageSource {
    pub fn spec(&self) -> SourceSpec {
        SourceSpec {
            layer: self.layer,
            channel: self.channel,
            invert: self.invert,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum FillSourceSpec {
    Color {
        color: Rgba,
    },
    /// A pattern registered with `register_pattern`.
    Pattern {
        id: String,
        #[serde(default)]
        offset: (i32, i32),
    },
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct LayerProps {
    pub name: Option<String>,
    pub visible: Option<bool>,
    pub opacity: Option<f32>,
    pub fill_opacity: Option<f32>,
    pub blend_mode: Option<BlendMode>,
    pub locks: Option<Locks>,
    pub clipped: Option<bool>,
    pub pass_through: Option<bool>,
    pub expanded: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct MaskProps {
    pub enabled: Option<bool>,
    pub linked: Option<bool>,
    pub density: Option<f32>,
    pub feather: Option<f32>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
pub enum Command {
    // ---- history
    Undo,
    Redo,
    JumpHistory {
        index: usize,
    },
    ClearHistory,
    MarkSaved,

    // ---- document
    RenameDocument {
        name: String,
    },
    SetDpi {
        dpi: f64,
    },
    SetDepth {
        depth: BitDepth,
    },
    /// Image ▸ Mode: RGB Color, Grayscale, Indexed Color or Duotone.
    ConvertMode {
        mode: ModeTarget,
    },
    /// Image ▸ Mode ▸ Color Table (Indexed Color).
    SetColorTable {
        palette: Vec<[u8; 3]>,
    },
    /// Converts pixels to `space` (`convert`), or only re-tags the document.
    SetColorSpace {
        space: engine_color::ColorSpace,
        convert: bool,
    },
    AddGuide {
        horizontal: bool,
        position: f64,
    },
    RemoveGuide {
        index: usize,
    },
    ClearGuides,

    // ---- layer structure
    NewLayer {
        name: Option<String>,
        above: Option<LayerId>,
    },
    NewGroup {
        name: Option<String>,
        above: Option<LayerId>,
    },
    AddAdjustmentLayer {
        adjustment: Adjustment,
        above: Option<LayerId>,
    },
    EditAdjustment {
        id: LayerId,
        adjustment: Adjustment,
    },
    AddFillLayer {
        fill: FillContent,
        above: Option<LayerId>,
    },
    EditFill {
        id: LayerId,
        fill: FillContent,
    },
    DeleteLayers {
        ids: Vec<LayerId>,
    },
    DuplicateLayers {
        ids: Vec<LayerId>,
    },
    MoveLayer {
        id: LayerId,
        parent: Option<LayerId>,
        index: usize,
    },
    GroupLayers {
        ids: Vec<LayerId>,
        name: Option<String>,
    },
    Ungroup {
        id: LayerId,
    },
    SetLayerProps {
        id: LayerId,
        props: LayerProps,
    },
    SetActiveLayer {
        id: Option<LayerId>,
    },
    SetSelectedLayers {
        ids: Vec<LayerId>,
    },
    SetEffects {
        id: LayerId,
        effects: Vec<LayerEffect>,
        enabled: bool,
    },
    AddMask {
        id: LayerId,
        kind: NewMask,
    },
    DeleteMask {
        id: LayerId,
        apply: bool,
    },
    SetMaskProps {
        id: LayerId,
        props: MaskProps,
    },
    Rasterize {
        id: LayerId,
    },
    MergeDown {
        id: LayerId,
    },
    MergeVisible,
    Flatten {
        matte: Rgba,
    },
    StampVisible,
    LayerVia {
        id: LayerId,
        cut: bool,
    },

    // ---- pixel operations
    ApplyFilter {
        id: LayerId,
        #[serde(default)]
        target: Target,
        filter: Filter,
    },
    ApplyAdjustment {
        id: LayerId,
        #[serde(default)]
        target: Target,
        adjustment: Adjustment,
    },
    /// Auto Tone, Auto Contrast or Auto Color.
    AutoAdjust {
        id: LayerId,
        #[serde(default)]
        target: Target,
        #[serde(default)]
        options: AutoOptions,
    },
    Equalize {
        id: LayerId,
        #[serde(default)]
        target: Target,
        /// With a selection: change only the selection (otherwise the
        /// whole plane, mapped by the selection's histogram).
        #[serde(default = "yes")]
        selection_only: bool,
    },
    Desaturate {
        id: LayerId,
        #[serde(default)]
        target: Target,
    },
    Fill {
        id: LayerId,
        #[serde(default)]
        target: Target,
        source: FillSourceSpec,
        #[serde(default)]
        options: FillOptions,
    },
    Clear {
        id: LayerId,
        #[serde(default)]
        target: Target,
        background: Rgba,
    },
    StrokeSelection {
        id: LayerId,
        width: u32,
        color: Rgba,
        location: StrokeLocation,
        #[serde(default)]
        options: FillOptions,
    },
    BucketFill {
        id: LayerId,
        x: i32,
        y: i32,
        source: FillSourceSpec,
        tolerance: u8,
        contiguous: bool,
        anti_alias: bool,
        sample_merged: bool,
        #[serde(default)]
        options: FillOptions,
        #[serde(default)]
        target: Target,
    },
    /// Image ▸ Apply Image.
    ApplyImage {
        id: LayerId,
        #[serde(default)]
        target: Target,
        source: ImageSource,
        #[serde(default)]
        mask: Option<ImageSource>,
        options: CalcOptions,
        #[serde(default)]
        preserve_transparency: bool,
    },
    /// Image ▸ Calculations into this document (a new channel or the selection).
    Calculations {
        source1: ImageSource,
        source2: ImageSource,
        #[serde(default)]
        mask: Option<ImageSource>,
        options: CalcOptions,
        result: CalcResult,
    },
    /// Image ▸ Trim.
    Trim {
        basis: TrimBasis,
        sides: TrimSides,
    },
    /// Magic Eraser click.
    MagicErase {
        id: LayerId,
        x: i32,
        y: i32,
        options: MagicEraseOptions,
    },
    Gradient {
        id: LayerId,
        #[serde(default)]
        target: Target,
        gradient: GradientFill,
        #[serde(default)]
        options: FillOptions,
    },

    // ---- brush strokes (begin → add* → end/cancel)
    StrokeBegin {
        layer: LayerId,
        params: StrokeParams,
    },
    StrokeAdd {
        points: Vec<StrokePoint>,
    },
    StrokeEnd,
    StrokeCancel,

    // ---- selection
    Select {
        shape: SelectShape,
        #[serde(default)]
        mode: CombineMode,
        #[serde(default = "yes")]
        anti_alias: bool,
        #[serde(default)]
        feather: f32,
    },
    SelectAll,
    Deselect,
    Reselect,
    InvertSelection,
    ModifySelection {
        op: Modify,
    },
    MagicWand {
        layer: Option<LayerId>,
        x: i32,
        y: i32,
        tolerance: u8,
        contiguous: bool,
        anti_alias: bool,
        sample_merged: bool,
        #[serde(default)]
        mode: CombineMode,
    },
    ColorRange {
        color: [u8; 3],
        fuzziness: f32,
        #[serde(default)]
        mode: CombineMode,
    },
    QuickSelectBegin {
        layer: Option<LayerId>,
        options: QuickSelectOptions,
    },
    QuickSelectAdd {
        points: Vec<Point>,
    },
    QuickSelectEnd,
    QuickSelectCancel,
    SelectAndMask {
        layer: Option<LayerId>,
        #[serde(default)]
        options: RefineOptions,
    },
    LoadSelection {
        id: LayerId,
        from_mask: bool,
        #[serde(default)]
        invert: bool,
        #[serde(default)]
        mode: CombineMode,
    },
    TransformSelection {
        matrix: [f64; 9],
    },

    // ---- alpha channels
    /// Select ▸ Save Selection: to a new channel, or combined into one.
    SaveSelection {
        #[serde(default)]
        channel: Option<u32>,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        mode: CombineMode,
    },
    /// Select ▸ Load Selection from an alpha channel.
    LoadChannel {
        channel: u32,
        #[serde(default)]
        invert: bool,
        #[serde(default)]
        mode: CombineMode,
    },
    /// Selection from a channel of the composite (luminosity, R, G or B).
    LoadCompositeChannel {
        channel: CompositeChannel,
        #[serde(default)]
        invert: bool,
        #[serde(default)]
        mode: CombineMode,
    },
    NewChannel {
        #[serde(default)]
        name: Option<String>,
    },
    DuplicateChannel {
        channel: u32,
    },
    DeleteChannel {
        channel: u32,
    },
    MoveChannel {
        channel: u32,
        index: usize,
    },
    SetChannelProps {
        channel: u32,
        props: ChannelProps,
    },

    // ---- transforms
    Transform {
        ids: Vec<LayerId>,
        matrix: [f64; 9],
        #[serde(default)]
        filter: Resample,
    },
    Move {
        ids: Vec<LayerId>,
        dx: f64,
        dy: f64,
    },
    FlipLayers {
        ids: Vec<LayerId>,
        horizontal: bool,
    },
    /// Layer ▸ New ▸ Artboard (empty), or Artboard from Layers when `ids`
    /// names top-level layers. The canvas grows to hold it. Returns its id.
    NewArtboard {
        #[serde(default)]
        name: Option<String>,
        artboard: engine_document::layer::Artboard,
        #[serde(default)]
        ids: Vec<LayerId>,
    },
    /// Artboard options, Convert to Artboard (on a top-level group) and
    /// Convert to Group (`artboard: null`).
    SetArtboard {
        id: LayerId,
        artboard: Option<engine_document::layer::Artboard>,
    },
    /// Layer ▸ Align: moves the layers so an edge or center of their
    /// content lines up with the others, the selection or the canvas.
    AlignLayers {
        ids: Vec<LayerId>,
        #[serde(default)]
        to: engine_tools::align::AlignTo,
        edge: engine_tools::align::AlignEdge,
    },
    /// Layer ▸ Distribute (three layers or more).
    DistributeLayers {
        ids: Vec<LayerId>,
        how: engine_tools::align::Distribute,
    },

    // ---- canvas
    Crop {
        rect: IRect,
        #[serde(default = "yes")]
        delete_cropped: bool,
    },
    CropRotated {
        cx: f64,
        cy: f64,
        width: u32,
        height: u32,
        angle: f64,
        #[serde(default)]
        filter: Resample,
        #[serde(default = "yes")]
        delete_cropped: bool,
    },
    Straighten {
        angle: f64,
        #[serde(default)]
        filter: Resample,
    },
    CanvasSize {
        width: u32,
        height: u32,
        #[serde(default)]
        anchor: Anchor,
        #[serde(default = "white")]
        extension: Rgba,
    },
    ImageSize {
        width: u32,
        height: u32,
        #[serde(default)]
        filter: Resample,
        dpi: Option<f64>,
    },
    RotateCanvas {
        rotation: Rotation,
        #[serde(default)]
        filter: Resample,
    },
    FlipCanvas {
        horizontal: bool,
    },
    RevealAll,

    // ---- vector, text, smart objects
    AddText {
        text: String,
        style: TextStyle,
        origin: (f32, f32),
        #[serde(default)]
        box_width: Option<f32>,
        #[serde(default)]
        box_height: Option<f32>,
        #[serde(default)]
        runs: Vec<TextRun>,
        #[serde(default)]
        path: Option<TextPath>,
        #[serde(default)]
        warp: Option<TextWarp>,
        #[serde(default)]
        above: Option<LayerId>,
    },
    EditText {
        id: LayerId,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        style: Option<TextStyle>,
        #[serde(default)]
        origin: Option<(f32, f32)>,
        /// Absent: keep; `null`: point text; number: box text.
        #[serde(default, deserialize_with = "double_option")]
        box_width: Option<Option<f32>>,
        /// Absent: keep; `null`: auto height; number: fixed height (overset).
        #[serde(default, deserialize_with = "double_option")]
        box_height: Option<Option<f32>>,
        #[serde(default)]
        runs: Option<Vec<TextRun>>,
        /// Absent: keep; `null`: release from path; value: type on a path.
        #[serde(default, deserialize_with = "double_option")]
        path: Option<Option<TextPath>>,
        /// Absent: keep; `null`: remove warp; value: set warp.
        #[serde(default, deserialize_with = "double_option")]
        warp: Option<Option<TextWarp>>,
        /// Optional history label (defaults to "Edit Type").
        #[serde(default)]
        label: Option<String>,
    },
    /// Type ▸ Create Work Path: turns glyph outlines into the work path; returns its id.
    TextToWorkPath {
        id: LayerId,
    },
    /// Type ▸ Convert to Shape: replaces a text layer with a shape layer of its outlines.
    TextToShape {
        id: LayerId,
    },
    AddShape {
        name: Option<String>,
        shape: ShapeSpec,
        fill: Option<Rgba>,
        stroke: Option<StrokeStyle>,
        above: Option<LayerId>,
    },
    AddPath {
        name: Option<String>,
        path: Vec<PathCmd>,
        fill: Option<Rgba>,
        stroke: Option<StrokeStyle>,
        above: Option<LayerId>,
    },
    EditShape {
        id: LayerId,
        path: Option<Vec<PathCmd>>,
        /// Absent: keep; `null`: remove; value: set.
        #[serde(default, deserialize_with = "double_option")]
        fill: Option<Option<Rgba>>,
        #[serde(default, deserialize_with = "double_option")]
        stroke: Option<Option<StrokeStyle>>,
    },
    PathToSelection {
        /// A bare command list (the pen's selection mode)...
        #[serde(default)]
        path: Option<Vec<PathCmd>>,
        /// ...or a path reference.
        #[serde(default)]
        source: Option<PathRef>,
        #[serde(default)]
        mode: CombineMode,
        #[serde(default)]
        feather: f32,
        #[serde(default = "yes")]
        antialias: bool,
    },

    // ---- Paths panel and vector masks
    /// A new, empty saved path; returns its id.
    NewPath {
        name: Option<String>,
    },
    /// Replaces a path's subpaths; without `path`, the work path (created
    /// when missing). Returns the path id. Path ids are named `path`, as
    /// channel ids are named `channel` (`id` always names a layer).
    SetPath {
        #[serde(default)]
        path: Option<u32>,
        data: VectorPath,
    },
    /// Renames a path; the work path becomes a saved path (Save Path).
    RenamePath {
        path: u32,
        name: String,
    },
    DeletePath {
        path: u32,
    },
    DuplicatePath {
        path: u32,
        name: Option<String>,
    },
    MovePath {
        path: u32,
        index: usize,
    },
    // ---- layer comps (ids are named `comp`)
    /// Records the current state of the layers; returns the comp id.
    NewLayerComp {
        name: Option<String>,
        #[serde(default)]
        comment: String,
        #[serde(default = "yes")]
        visibility: bool,
        #[serde(default = "yes")]
        position: bool,
        #[serde(default = "yes")]
        appearance: bool,
    },
    /// Records the current state of the layers again.
    UpdateLayerComp {
        comp: u32,
    },
    ApplyLayerComp {
        comp: u32,
    },
    /// Name, comment and what the comp restores; omitted fields stay.
    SetLayerComp {
        comp: u32,
        name: Option<String>,
        comment: Option<String>,
        visibility: Option<bool>,
        position: Option<bool>,
        appearance: Option<bool>,
    },
    DeleteLayerComp {
        comp: u32,
    },
    DuplicateLayerComp {
        comp: u32,
    },
    MoveLayerComp {
        comp: u32,
        index: usize,
    },
    // ---- frame animation timeline
    TimelineAddFrame {
        #[serde(default)]
        delay_ms: Option<u32>,
        #[serde(default)]
        after: Option<u32>,
    },
    TimelineDuplicateFrame {
        frame: u32,
    },
    TimelineDeleteFrame {
        frame: u32,
    },
    TimelineSelectFrame {
        frame: u32,
    },
    TimelineUpdateFrame {
        frame: u32,
    },
    TimelineSetDelay {
        frame: u32,
        delay_ms: u32,
    },
    TimelineMoveFrame {
        frame: u32,
        index: usize,
    },
    TimelineSetLoop {
        loop_count: u16,
    },
    TimelineTween {
        from: u32,
        to: u32,
        count: u32,
        #[serde(default = "yes")]
        opacity: bool,
        #[serde(default = "yes")]
        position: bool,
    },
    TimelineMakeFromLayers {
        #[serde(default)]
        delay_ms: Option<u32>,
    },
    /// Make Work Path from the selection; returns the work path id.
    SelectionToPath {
        tolerance: f32,
    },
    FillPath {
        source: PathRef,
        id: LayerId,
        #[serde(default)]
        target: Target,
        fill: FillSourceSpec,
        #[serde(default)]
        options: FillOptions,
        #[serde(default)]
        feather: f32,
        #[serde(default = "yes")]
        antialias: bool,
    },
    StrokePath {
        source: PathRef,
        id: LayerId,
        params: StrokeParams,
        #[serde(default)]
        simulate_pressure: bool,
    },
    AddVectorMask {
        id: LayerId,
        mask: VectorMaskSpec,
    },
    SetVectorMask {
        id: LayerId,
        #[serde(flatten)]
        props: VectorMaskProps,
    },
    DeleteVectorMask {
        id: LayerId,
    },
    RasterizeVectorMask {
        id: LayerId,
    },
    ConvertToSmartObject {
        id: LayerId,
    },
    SetSmartFilters {
        id: LayerId,
        filters: Vec<SmartFilter>,
    },

    // ---- retouching and distortion
    Patch {
        id: LayerId,
        dx: i32,
        dy: i32,
    },
    Repair {
        id: LayerId,
    },
    ContentAwareFill {
        id: LayerId,
        #[serde(default)]
        options: ContentAwareFill,
    },
    ContentAwareMove {
        id: LayerId,
        dx: i32,
        dy: i32,
        #[serde(default)]
        options: ContentAwareMoveOptions,
    },
    ContentAwareScale {
        id: LayerId,
        #[serde(flatten)]
        options: ContentAwareScaleOptions,
    },
    PuppetWarp {
        id: LayerId,
        #[serde(flatten)]
        options: PuppetWarpOptions,
    },
    PerspectiveWarp {
        id: LayerId,
        #[serde(flatten)]
        options: PerspectiveWarpOptions,
    },
    AutoAlignLayers {
        ids: Vec<LayerId>,
        #[serde(default)]
        options: AutoAlignOptions,
    },
    AutoBlendLayers {
        ids: Vec<LayerId>,
        #[serde(default)]
        options: AutoBlendOptions,
    },
    Photomerge {
        ids: Vec<LayerId>,
        #[serde(default)]
        options: PhotomergeOptions,
    },
    MergeHdr {
        ids: Vec<LayerId>,
        #[serde(default)]
        options: MergeHdrOptions,
    },
    LiquifyBegin {
        layer: LayerId,
    },
    LiquifyDab {
        tool: LiquifyTool,
        x: f64,
        y: f64,
        brush: LiquifyBrush,
    },
    LiquifyEndStroke,
    LiquifyReset,
    LiquifyCommit,
    LiquifyCancel,
    MeshWarp {
        id: LayerId,
        src: IRect,
        cols: usize,
        rows: usize,
        points: Vec<[f64; 2]>,
        #[serde(default)]
        filter: Resample,
    },
    Displace {
        id: LayerId,
        map: LayerId,
        scale_x: f32,
        scale_y: f32,
        #[serde(default)]
        filter: Resample,
    },

    // ---- live previews (begin → set* → commit/cancel). Each `preview-set`
    // replaces the previous preview; commit records one history step.
    PreviewBegin {
        label: String,
    },
    /// `command: null` reverts to the state at preview-begin.
    PreviewSet {
        command: Option<Box<Command>>,
    },
    PreviewCommit,
    PreviewCancel,
}

fn double_option<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}

fn yes() -> bool {
    true
}
fn white() -> Rgba {
    Rgba::WHITE
}

impl Command {
    pub fn is_stroke_session(&self) -> bool {
        matches!(
            self,
            Command::StrokeAdd { .. } | Command::StrokeEnd | Command::StrokeCancel
        )
    }

    pub fn is_quick_select_session(&self) -> bool {
        matches!(
            self,
            Command::QuickSelectAdd { .. } | Command::QuickSelectEnd | Command::QuickSelectCancel
        )
    }

    pub fn is_liquify_session(&self) -> bool {
        matches!(
            self,
            Command::LiquifyDab { .. }
                | Command::LiquifyEndStroke
                | Command::LiquifyReset
                | Command::LiquifyCommit
                | Command::LiquifyCancel
        )
    }

    pub fn is_preview_session(&self) -> bool {
        matches!(
            self,
            Command::PreviewSet { .. } | Command::PreviewCommit | Command::PreviewCancel
        )
    }

    /// Commands that only touch undoable document state and can therefore
    /// be previewed (rolled back and re-applied).
    pub fn previewable(&self) -> bool {
        matches!(
            self,
            Command::ApplyFilter { .. }
                | Command::ApplyImage { .. }
                | Command::ConvertMode { .. }
                | Command::SetColorTable { .. }
                | Command::ApplyAdjustment { .. }
                | Command::AutoAdjust { .. }
                | Command::Equalize { .. }
                | Command::Desaturate { .. }
                | Command::Fill { .. }
                | Command::Clear { .. }
                | Command::Gradient { .. }
                | Command::StrokeSelection { .. }
                | Command::Transform { .. }
                | Command::TransformSelection { .. }
                | Command::Move { .. }
                | Command::MeshWarp { .. }
                | Command::Displace { .. }
                | Command::EditAdjustment { .. }
                | Command::EditFill { .. }
                | Command::SetEffects { .. }
                | Command::SetLayerProps { .. }
                | Command::SetMaskProps { .. }
                | Command::SetVectorMask { .. }
                | Command::FillPath { .. }
                | Command::SetSmartFilters { .. }
                | Command::EditText { .. }
                | Command::EditShape { .. }
                | Command::ModifySelection { .. }
                | Command::SetChannelProps { .. }
                | Command::Patch { .. }
                | Command::Repair { .. }
                | Command::ContentAwareFill { .. }
                | Command::ContentAwareMove { .. }
                | Command::ContentAwareScale { .. }
                | Command::PuppetWarp { .. }
                | Command::PerspectiveWarp { .. }
                | Command::ImageSize { .. }
                | Command::CanvasSize { .. }
                | Command::RotateCanvas { .. }
                | Command::CropRotated { .. }
                | Command::Straighten { .. }
                | Command::AddText { .. }
                | Command::AddShape { .. }
                | Command::AddPath { .. }
                | Command::AddAdjustmentLayer { .. }
                | Command::AddFillLayer { .. }
                | Command::ColorRange { .. }
                | Command::SelectAndMask { .. }
                | Command::LoadSelection { .. }
                | Command::LoadChannel { .. }
                | Command::LoadCompositeChannel { .. }
        )
    }
}
