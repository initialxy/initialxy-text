//! App chrome CSS: layout and typography only. Colors come from GTK
//! theme variables (`@borders`, `@accent_color`, …); font family and
//! size declarations come from `FontModel::css`, the single font
//! owner. Mirrors `preview_style`'s role for the preview surface.

use crate::font::FontModel;

/// Build the application CSS for one resolved font snapshot.
pub fn chrome_css(model: &FontModel) -> String {
    let mut css = r#"
.tabbar { border-bottom: 1px solid @borders; min-height: 36px; background: @window_bg_color; }
.tabbar .tab { border-right: 1px solid @borders; }
.tabbar .tab.active { box-shadow: inset 0 2px 0 @accent_color; }
.tabbar .tab button { background: transparent; border: none; border-radius: 0; padding: 0 14px; box-shadow: none; }
.tabbar .tab button.tab-close { padding: 0 8px; }
.tabbar .dirty-dot { background: @warning_color; border-radius: 50%; min-width: 8px; min-height: 8px; margin: 0 8px 0 2px; }
paned { background: @borders; }
paned:hover { background: @accent_color; }
.findbar { background: @popover_bg_color; border: 1px solid @borders; border-radius: 8px; padding: 8px; }
.findbar .toggle { border-radius: 5px; border: 1px solid @borders; background: transparent; }
.findbar .icon-btn { min-width: 30px; min-height: 30px; padding: 0; }
.findbar .toggle.on { border-color: @accent_color; }
.error { color: @error_color; }
.palette { background: @popover_bg_color; border: 1px solid @borders; border-radius: 10px; padding: 6px; }
.palette entry { background: transparent; border: none; border-bottom: 1px solid @borders; border-radius: 0; padding: 13px 16px; box-shadow: none; }
.palette-blocker { background: @shade_color; }
.palette-row { background: transparent; border: none; border-radius: 6px; padding: 8px 10px; box-shadow: none; }
.palette-row:hover { background: @shade_color; }
.palette-row.active { background: @accent_color; color: @accent_fg_color; }
.palette-group { padding: 8px 10px 2px; }
.quick-start { margin: 24px; }
.quick-start-shortcut { margin-left: 12px; }
.quick-start-key { background: @shade_color; border: 1px solid @borders; border-radius: 5px; padding: 3px 7px; }
"#
    .to_string();
    css.push_str(&model.css());
    css
}
