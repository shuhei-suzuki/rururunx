use super::{Adapter, template::Template};
use crate::cockpit::{
    sanitize,
    server::{Capture, Pane, Refusal, Screen},
};
use std::sync::Arc;

pub(super) fn parse(payload: &[u8]) -> Result<Screen, Refusal> {
    use super::identity::{flag, in_mode, number};
    let end = payload
        .iter()
        .position(|byte| *byte == b'\n')
        .ok_or(Refusal::TargetStale)?;
    let (header, contents) = (&payload[..end], &payload[end + 1..]);
    let header = std::str::from_utf8(header).map_err(|_| Refusal::TargetStale)?;
    let mut fields = header.split('\t');
    let [width, height, x, y, alternate, mode] = std::array::from_fn(|_| fields.next());
    if fields.next().is_some() {
        return Err(Refusal::TargetStale);
    }
    let size = || -> Option<_> {
        let width = number::<u32>(width?)?;
        let height = number::<u32>(height?)?;
        let x = number::<u32>(x?)?;
        let y = number::<u32>(y?)?;
        let alternate_on = flag(alternate?)?;
        let mode_on = in_mode(mode?)?;
        (width > 0 && height > 0).then_some((width, height, x, y, alternate_on, mode_on))
    };
    let (width, height, x, y, alternate_on, mode_on) = size().ok_or(Refusal::TargetStale)?;
    let cells = sanitize::screen(contents);
    if cells.len() > crate::cockpit::limits::COCKPIT_FRAME_BYTES {
        return Err(Refusal::TooLarge);
    }
    Ok(Screen {
        width,
        height,
        cursor: (x < width && y < height).then_some([x, y]),
        alternate_on,
        mode_on,
        cells,
    })
}

impl Adapter {
    pub(in crate::cockpit) async fn capture(
        self: &Arc<Self>,
        pane: Pane,
    ) -> Result<Capture, Refusal> {
        let observed = self.observed(pane)?;
        let bytes = self
            .guarded(
                observed.admission.clone(),
                Template::Snapshot(&observed.row.identity),
            )
            .await?;
        let screen = parse(&bytes)?;
        if !self.pane_current(pane) {
            return Err(Refusal::TargetStale);
        }
        Ok(Capture { pane, screen })
    }
}
