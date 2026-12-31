//! Whether the screen has gamma 2.2, which KWin tells its apps through `color-management-v1`.
//! Chrome converts its colours then, so the Electron app looked a little lighter where it is dark.

#[cfg(not(target_os = "linux"))]
pub const fn has_gamma_22() -> bool {
    false
}

#[cfg(target_os = "linux")]
pub use wayland::has_gamma_22;

#[cfg(target_os = "linux")]
mod wayland {
    use wayland_client::globals::{GlobalListContents, registry_queue_init};
    use wayland_client::protocol::{wl_output::WlOutput, wl_registry::WlRegistry};
    use wayland_client::{Connection, Dispatch, QueueHandle, WEnum, delegate_noop};
    use wayland_protocols::wp::color_management::v1::client::{
        wp_color_management_output_v1::WpColorManagementOutputV1,
        wp_color_manager_v1::{TransferFunction, WpColorManagerV1},
        wp_image_description_info_v1::{self, WpImageDescriptionInfoV1},
        wp_image_description_v1::{self, WpImageDescriptionV1},
    };

    /// `tf_power` counts in ten thousandths.
    const POWER_2_2: u32 = 22_000;

    #[derive(Default)]
    struct Screen {
        is_described: bool,
        has_gamma_22: bool,
    }

    pub fn has_gamma_22() -> bool {
        std::env::var_os("WAYLAND_DISPLAY").is_some() && ask().unwrap_or(false)
    }

    fn ask() -> Option<bool> {
        let connection = Connection::connect_to_env().ok()?;
        let (globals, mut queue) = registry_queue_init::<Screen>(&connection).ok()?;
        let handle = queue.handle();
        let manager: WpColorManagerV1 = globals.bind(&handle, 1..=1, ()).ok()?;
        let output = globals
            .contents()
            .clone_list()
            .into_iter()
            .find(|global| global.interface == "wl_output")?;
        let output: WlOutput = globals.registry().bind(output.name, 1, &handle, ());

        let mut screen = Screen::default();
        let description = manager
            .get_output(&output, &handle, ())
            .get_image_description(&handle, ());
        queue.roundtrip(&mut screen).ok()?;
        if !screen.is_described {
            return None;
        }
        description.get_information(&handle, ());
        queue.roundtrip(&mut screen).ok()?;
        Some(screen.has_gamma_22)
    }

    impl Dispatch<WpImageDescriptionV1, ()> for Screen {
        fn event(
            screen: &mut Self,
            _: &WpImageDescriptionV1,
            event: wp_image_description_v1::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let wp_image_description_v1::Event::Ready { .. } = event {
                screen.is_described = true;
            }
        }
    }

    impl Dispatch<WpImageDescriptionInfoV1, ()> for Screen {
        fn event(
            screen: &mut Self,
            _: &WpImageDescriptionInfoV1,
            event: wp_image_description_info_v1::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            use wp_image_description_info_v1::Event;
            screen.has_gamma_22 |= matches!(
                event,
                Event::TfNamed {
                    tf: WEnum::Value(TransferFunction::Gamma22)
                } | Event::TfPower { eexp: POWER_2_2 }
            );
        }

        wayland_client::event_created_child!(Self, WpImageDescriptionInfoV1, []);
    }

    impl Dispatch<WlRegistry, GlobalListContents> for Screen {
        fn event(
            _: &mut Self,
            _: &WlRegistry,
            _: <WlRegistry as wayland_client::Proxy>::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    delegate_noop!(Screen: ignore WlOutput);
    delegate_noop!(Screen: ignore WpColorManagerV1);
    delegate_noop!(Screen: ignore WpColorManagementOutputV1);
}
