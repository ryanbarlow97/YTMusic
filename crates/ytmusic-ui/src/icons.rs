use iced::widget::{Text, container};
use iced::{Color, Element, Padding, Theme};
use lucide_icons::iced as lc;

/// Render a Lucide icon with exact pixel size and color.
pub fn styled<'a>(icon: Text<'a, Theme>, size: f32, color: Color) -> Text<'a, Theme> {
    icon.size(size).color(color)
}

/// Optically centered Play glyph (+1.5px left optical nudge inside circular buttons).
pub fn play_optical<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    container(lc::icon_play().size(size).color(color))
        .padding(Padding {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: (size * 0.08).round().max(1.0),
        })
        .into()
}

pub fn play<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_play(), size, color)
}
pub fn pause<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_pause(), size, color)
}
pub fn skip_back<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_skip_back(), size, color)
}
pub fn skip_forward<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_skip_forward(), size, color)
}
pub fn shuffle<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_shuffle(), size, color)
}
pub fn repeat<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_repeat(), size, color)
}
pub fn repeat_one<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_repeat_1(), size, color)
}
pub fn heart<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_heart(), size, color)
}
pub fn thumbs_up<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_thumbs_up(), size, color)
}
pub fn thumbs_down<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_thumbs_down(), size, color)
}
pub fn search<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_search(), size, color)
}
pub fn home<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_home(), size, color)
}
pub fn compass<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_compass(), size, color)
}
pub fn library<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_library(), size, color)
}
pub fn clock<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_clock(), size, color)
}
pub fn download<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_download(), size, color)
}
pub fn circle_arrow_down<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_circle_arrow_down(), size, color)
}
pub fn check_circle<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_check_circle_2(), size, color)
}
pub fn settings<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_settings(), size, color)
}
pub fn list_music<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_list_music(), size, color)
}
pub fn list_plus<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_list_plus(), size, color)
}
pub fn music<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_music(), size, color)
}
pub fn lyrics<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_mic_2(), size, color)
}
pub fn radio<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_radio(), size, color)
}
pub fn sliders<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_sliders_horizontal(), size, color)
}
pub fn disc<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_disc_3(), size, color)
}
pub fn maximize<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_maximize_2(), size, color)
}
pub fn minimize<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_minimize_2(), size, color)
}
pub fn window_maximize<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_square(), size, color)
}
pub fn close<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_x(), size, color)
}
pub fn check<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_check(), size, color)
}
pub fn plus<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_plus(), size, color)
}
pub fn minus<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_minus(), size, color)
}
pub fn chevron_left<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_chevron_left(), size, color)
}
pub fn chevron_right<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_chevron_right(), size, color)
}
pub fn chevron_down<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_chevron_down(), size, color)
}
pub fn chevron_up<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_chevron_up(), size, color)
}
pub fn pin<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_pin(), size, color)
}
pub fn pin_off<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_pin_off(), size, color)
}
pub fn more<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_ellipsis(), size, color)
}
pub fn trash<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_trash_2(), size, color)
}
pub fn folder<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_folder_open(), size, color)
}
pub fn external<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_external_link(), size, color)
}
pub fn wifi<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_wifi(), size, color)
}
pub fn wifi_off<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_wifi_off(), size, color)
}
pub fn moon<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_moon(), size, color)
}
pub fn sun<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_sun(), size, color)
}
pub fn monitor<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_monitor(), size, color)
}
pub fn sparkles<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_sparkles(), size, color)
}
pub fn flame<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_flame(), size, color)
}
pub fn chart<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_bar_chart_2(), size, color)
}
pub fn user<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_user(), size, color)
}
pub fn log_in<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_log_in(), size, color)
}
pub fn log_out<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_log_out(), size, color)
}
pub fn key<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_key(), size, color)
}
pub fn keyboard<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_keyboard(), size, color)
}
pub fn bell<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_bell(), size, color)
}
pub fn video<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_video(), size, color)
}
pub fn pip<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_picture_in_picture_2(), size, color)
}
pub fn share<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_share_2(), size, color)
}
pub fn link<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_link(), size, color)
}
pub fn copy<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_copy(), size, color)
}
pub fn refresh<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_refresh_cw(), size, color)
}
pub fn panel_right<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_panel_right(), size, color)
}
pub fn panel_left<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_panel_left(), size, color)
}
pub fn headphones<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_headphones(), size, color)
}
pub fn grip<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_grip_vertical(), size, color)
}
pub fn pencil<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_pencil(), size, color)
}
pub fn sort<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_arrow_up_down(), size, color)
}
pub fn volume_high<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_volume_2(), size, color)
}
pub fn volume_low<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_volume_1(), size, color)
}
pub fn volume_mute<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_volume_x(), size, color)
}
pub fn alert<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_alert_circle(), size, color)
}
pub fn info<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_info(), size, color)
}
pub fn bookmark<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_bookmark(), size, color)
}
pub fn bookmark_check<'a>(size: f32, color: Color) -> Text<'a, Theme> {
    styled(lc::icon_bookmark_check(), size, color)
}
