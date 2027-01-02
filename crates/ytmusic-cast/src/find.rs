//! Looks for devices on the network.

use mdns_sd::{ResolvedService, ServiceDaemon, ServiceEvent};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use ytmusic_core::CastDevice;

const SERVICE: &str = "_googlecast._tcp.local.";

/// Looks until it is dropped.
pub struct Search(ServiceDaemon);

impl Search {
    /// Tells of each device that it finds, and again when something about one changes. Has to be called within
    /// a Tokio runtime.
    pub fn start() -> Result<(Self, UnboundedReceiver<CastDevice>), String> {
        let search = ServiceDaemon::new().map(Self);
        let search = search.map_err(|why| why.to_string())?;
        let events = search.0.browse(SERVICE).map_err(|why| why.to_string())?;
        let (tell, found) = unbounded_channel();
        tokio::spawn(async move {
            while let Ok(event) = events.recv_async().await {
                if let ServiceEvent::ServiceResolved(about) = event
                    && let Some(device) = device_of(&about)
                    && tell.send(device).is_err()
                {
                    break;
                }
            }
        });
        Ok((search, found))
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        let _ = self.0.shutdown();
    }
}

fn device_of(about: &ResolvedService) -> Option<CastDevice> {
    let said = |key| {
        let value = about.get_property_val_str(key)?.trim();
        (!value.is_empty()).then(|| value.to_owned())
    };
    let address = about.get_addresses_v4().into_iter().min()?;
    Some(CastDevice {
        id: said("id")?,
        name: said("fn").or_else(|| said("md"))?,
        address: address.into(),
        port: about.port,
    })
}
