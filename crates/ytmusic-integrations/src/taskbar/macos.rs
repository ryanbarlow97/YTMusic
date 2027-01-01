//! A bar over the icon in the dock.

use super::{STEPS, Seen};
use objc2::rc::Retained;
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSImage, NSImageView, NSProgressIndicator, NSProgressIndicatorStyle,
};
use objc2_foundation::{NSData, NSPoint, NSRect, NSSize};

/// A program without a bundle has no icon of its own.
const ICON: &[u8] = include_bytes!("../../../../assets/ytmusic.svg");
const BAR: f64 = 16.0;

#[derive(Debug, Default)]
pub struct Place {
    bar: Option<Retained<NSProgressIndicator>>,
}

impl Place {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn show(&mut self, seen: Seen) {
        // Nothing but the main thread may draw
        let Some(main) = MainThreadMarker::new() else {
            return;
        };
        let app = NSApplication::sharedApplication(main);
        let tile = app.dockTile();
        let Some(share) = seen.share else {
            if let Some(bar) = &self.bar {
                bar.setHidden(true);
                tile.display();
            }
            return;
        };
        let bar = self.bar.get_or_insert_with(|| {
            let size = tile.size();
            let at = |height| NSRect::new(NSPoint::ZERO, NSSize::new(size.width, height));
            let icon = NSImageView::initWithFrame(NSImageView::alloc(main), at(size.height));
            let picture = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(ICON));
            if let Some(picture) = picture {
                // SAFETY: it is a picture, which is all that this asks for
                unsafe { app.setApplicationIconImage(Some(&picture)) };
            }
            icon.setImage(app.applicationIconImage().as_deref());
            let bar = NSProgressIndicator::initWithFrame(NSProgressIndicator::alloc(main), at(BAR));
            bar.setStyle(NSProgressIndicatorStyle::Bar);
            bar.setIndeterminate(false);
            bar.setMinValue(0.0);
            bar.setMaxValue(STEPS);
            icon.addSubview(&bar);
            tile.setContentView(Some(&icon));
            bar
        });
        bar.setHidden(false);
        bar.setDoubleValue(f64::from(share));
        tile.display();
    }
}
