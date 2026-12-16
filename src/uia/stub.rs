//! Stub engine used off Windows or without the `uia` feature.

use super::*;

/// Uninhabited: `new` always fails on this platform/build.
pub(crate) enum Engine {}

impl Engine {
    pub(crate) fn new() -> Result<Self> {
        Err(unavailable(cfg!(windows)))
    }
    pub(crate) fn walk(
        &mut self,
        _: isize,
        _: usize,
        _: usize,
        _: Duration,
        _: &dyn Fn() -> Result<()>,
    ) -> Result<(Vec<UiNode>, Vec<Option<usize>>, bool)> {
        match *self {}
    }
    pub(crate) fn resolve(
        &mut self,
        _: isize,
        _: UiSelector,
        _: usize,
        _: Option<Point>,
        _: Duration,
        _: &dyn Fn() -> Result<()>,
    ) -> Result<UiNode> {
        match *self {}
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn act(
        &mut self,
        _: isize,
        _: UiSelector,
        _: usize,
        _: UiAction,
        _: Duration,
        _: &dyn Fn() -> Result<()>,
    ) -> Result<UiNode> {
        match *self {}
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn set_value(
        &mut self,
        _: isize,
        _: UiSelector,
        _: usize,
        _: String,
        _: Duration,
        _: &dyn Fn() -> Result<()>,
    ) -> Result<String> {
        match *self {}
    }
}
