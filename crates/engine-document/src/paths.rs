//! Vector paths kept by the document (the Paths panel) and vector masks.
//!
//! A [`VectorPath`] is a list of subpaths, each started by a `move-to`.
//! Each subpath carries an operation (Photoshop's path operations) that
//! combines its area with the area of the subpaths before it; `Merge`
//! subpaths join the previous one in a component filled by the even-odd
//! rule, as in PSD files. Areas are combined as coverage when the path is
//! rasterized, so no geometric boolean operations are needed. When the
//! first component subtracts or intersects, it acts on a full area.

use crate::layer::PathCmd;
use engine_core::error::{EngineError, EngineResult};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Photoshop keeps at most 998 saved paths (resources 2000–2997) plus the
/// work path.
pub const MAX_DOC_PATHS: usize = 999;
/// Hard bound on the commands of one path.
pub const MAX_PATH_COMMANDS: usize = 1_000_000;
/// Longest path name kept (Photoshop stores names as Pascal strings).
pub const MAX_PATH_NAME: usize = 255;

/// How a subpath combines with the area of the subpaths before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum PathOp {
    /// Union.
    #[default]
    Combine,
    /// Removes the subpath's area.
    Subtract,
    /// Keeps the common area.
    Intersect,
    /// Keeps the area covered by exactly one of the two.
    Exclude,
    /// Belongs to the previous subpath's component (Photoshop's merged
    /// shape components); the component is filled as one, even-odd.
    Merge,
}

impl PathOp {
    /// Combines coverage `acc` (the area so far) with a subpath's `c`.
    #[inline]
    pub fn apply(self, acc: f32, c: f32) -> f32 {
        match self {
            PathOp::Combine | PathOp::Merge => acc + c - acc * c,
            PathOp::Subtract => acc * (1.0 - c),
            PathOp::Intersect => acc * c,
            PathOp::Exclude => acc + c - 2.0 * acc * c,
        }
    }
}

/// Subpaths with their operations. `ops[i]` belongs to the `i`-th subpath;
/// subpaths without an entry combine.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VectorPath {
    pub commands: Vec<PathCmd>,
    #[serde(default)]
    pub ops: Vec<PathOp>,
}

impl VectorPath {
    pub fn new(commands: Vec<PathCmd>) -> Self {
        VectorPath {
            commands,
            ops: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// Number of subpaths (`move-to` commands).
    pub fn subpath_count(&self) -> usize {
        self.commands
            .iter()
            .filter(|c| matches!(c, PathCmd::MoveTo { .. }))
            .count()
    }

    pub fn op(&self, subpath: usize) -> PathOp {
        self.ops.get(subpath).copied().unwrap_or_default()
    }

    /// The commands of each subpath, with its operation.
    pub fn subpaths(&self) -> impl Iterator<Item = (PathOp, &[PathCmd])> {
        let mut starts: Vec<usize> = self
            .commands
            .iter()
            .enumerate()
            .filter(|(_, c)| matches!(c, PathCmd::MoveTo { .. }))
            .map(|(i, _)| i)
            .collect();
        starts.push(self.commands.len());
        (0..starts.len() - 1).map(move |i| (self.op(i), &self.commands[starts[i]..starts[i + 1]]))
    }

    /// Checks the commands (finite coordinates, starts with `move-to`,
    /// bounded length) and that there is no operation without a subpath.
    pub fn validate(&self, max_commands: usize) -> EngineResult<()> {
        if self.commands.len() > max_commands {
            return Err(EngineError::InvalidParameter("path is too long".into()));
        }
        if !matches!(self.commands.first(), None | Some(PathCmd::MoveTo { .. })) {
            return Err(EngineError::InvalidParameter(
                "a path must start with move-to".into(),
            ));
        }
        let finite = self.commands.iter().all(|c| match *c {
            PathCmd::MoveTo { x, y } | PathCmd::LineTo { x, y } => x.is_finite() && y.is_finite(),
            PathCmd::QuadTo { x1, y1, x, y } => [x1, y1, x, y].iter().all(|v| v.is_finite()),
            PathCmd::CubicTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => [x1, y1, x2, y2, x, y].iter().all(|v| v.is_finite()),
            PathCmd::Close => true,
        });
        if !finite {
            return Err(EngineError::InvalidParameter(
                "path coordinates must be finite".into(),
            ));
        }
        if self.ops.len() > self.subpath_count() {
            return Err(EngineError::InvalidParameter(
                "more path operations than subpaths".into(),
            ));
        }
        Ok(())
    }

    /// Applies `f` to every point, control points included.
    pub fn map_points(&mut self, mut f: impl FnMut(f32, f32) -> (f32, f32)) {
        let mut t = |x: &mut f32, y: &mut f32| (*x, *y) = f(*x, *y);
        for c in self.commands.iter_mut() {
            match c {
                PathCmd::MoveTo { x, y } | PathCmd::LineTo { x, y } => t(x, y),
                PathCmd::QuadTo { x1, y1, x, y } => {
                    t(x1, y1);
                    t(x, y);
                }
                PathCmd::CubicTo {
                    x1,
                    y1,
                    x2,
                    y2,
                    x,
                    y,
                } => {
                    t(x1, y1);
                    t(x2, y2);
                    t(x, y);
                }
                PathCmd::Close => {}
            }
        }
    }
}

/// A path of the Paths panel. At most one is the work path, the temporary
/// path the pen draws when no saved path is chosen.
#[derive(Clone, Debug, PartialEq)]
pub struct DocPath {
    pub id: u32,
    pub name: String,
    pub work: bool,
    pub path: Arc<VectorPath>,
}

/// A layer's vector mask: the path's area shows the layer. With `invert`,
/// the area outside the path shows it (an empty inverted path reveals all).
#[derive(Clone, Debug, PartialEq)]
pub struct VectorMask {
    pub path: Arc<VectorPath>,
    pub invert: bool,
    pub enabled: bool,
    /// Moves with the layer.
    pub linked: bool,
    /// 1: full effect; 0: the mask has no effect.
    pub density: f32,
    /// Gaussian sigma in pixels.
    pub feather: f32,
}

impl VectorMask {
    pub fn new(path: VectorPath, invert: bool) -> Self {
        VectorMask {
            path: Arc::new(path),
            invert,
            enabled: true,
            linked: true,
            density: 1.0,
            feather: 0.0,
        }
    }
}

pub fn validate_path_name(name: &str) -> EngineResult<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(EngineError::InvalidParameter("a path needs a name".into()));
    }
    Ok(name.chars().take(MAX_PATH_NAME).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x: f32) -> Vec<PathCmd> {
        vec![
            PathCmd::MoveTo { x, y: 0.0 },
            PathCmd::LineTo { x: x + 1.0, y: 0.0 },
            PathCmd::LineTo { x: x + 1.0, y: 1.0 },
            PathCmd::Close,
        ]
    }

    #[test]
    fn subpaths_carry_their_operations() {
        let mut p = VectorPath::new([square(0.0), square(5.0), square(9.0)].concat());
        p.ops = vec![PathOp::Combine, PathOp::Subtract];
        let subs: Vec<_> = p.subpaths().map(|(op, c)| (op, c.len())).collect();
        assert_eq!(
            subs,
            vec![
                (PathOp::Combine, 4),
                (PathOp::Subtract, 4),
                (PathOp::Combine, 4)
            ]
        );
        assert!(p.validate(100).is_ok());
        p.ops = vec![PathOp::Combine; 4];
        assert!(p.validate(100).is_err());
        assert!(VectorPath::new(vec![PathCmd::Close]).validate(10).is_err());
        assert!(VectorPath::new(square(f32::NAN)).validate(10).is_err());
    }

    #[test]
    fn operations_combine_coverage() {
        assert_eq!(PathOp::Combine.apply(1.0, 0.0), 1.0);
        assert_eq!(PathOp::Combine.apply(0.0, 1.0), 1.0);
        assert_eq!(PathOp::Subtract.apply(1.0, 1.0), 0.0);
        assert_eq!(PathOp::Intersect.apply(1.0, 0.0), 0.0);
        assert_eq!(PathOp::Exclude.apply(1.0, 1.0), 0.0);
        assert_eq!(PathOp::Exclude.apply(0.0, 1.0), 1.0);
    }
}
