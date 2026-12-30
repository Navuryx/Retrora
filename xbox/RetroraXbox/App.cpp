// Retrora for Xbox: the Retrora launcher, on the console.
//
// The same launcher as on Windows, screen for screen: the first-run setup, then the header, the
// sidebar (My builds / Browse / Account / Settings, and the game list), the status line along the
// bottom, and the same pages with the same words. The layout, colours, sizes and typeface are the
// Windows launcher's (src/main.rs, src/setup.rs, src/theme.rs; egui's default face, Ubuntu Light,
// ships in Assets). Where a Windows control has no meaning on a console (the window buttons,
// dropping a folder on the window, the tray) it is left out rather than imitated.
//
// Pressing Play runs the build the console downloaded (the real 1.8.1 paks, in this app's storage)
// in Retrora's engine, compiled into this package as retrora_engine.dll and drawing into a native
// swap chain panel. There is no browser, no web page and no website involved. Over the engine's
// lobby sit the real 1.8.1 client's own controls (docs/reference-1.8.1/07-lobby.jpg): the name
// tag, Match Type, Squad Fill and the Play button, which is what a Windows player sees after Play.
#include <windows.h>
#include <combaseapi.h>
#include <windows.ui.xaml.media.dxinterop.h>
#include <algorithm>
#include <climits>
#include <ctime>
#include <functional>
#include <cstring>
#include <cwchar>
#include <optional>
#include <string>
#include <string_view>
#include <utility>
#include <vector>
#include <winrt/Windows.ApplicationModel.h>
#include <winrt/Windows.ApplicationModel.Activation.h>
#include <winrt/Windows.Data.Json.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <winrt/Windows.Gaming.Input.h>
#include <winrt/Windows.Management.Deployment.h>
#include <winrt/Windows.Media.Core.h>
#include <winrt/Windows.Media.Playback.h>
#include <winrt/Windows.Networking.BackgroundTransfer.h>
#include <winrt/Windows.Security.Credentials.h>
#include <winrt/Windows.Storage.h>
#include <winrt/Windows.Storage.FileProperties.h>
#include <winrt/Windows.Storage.Streams.h>
#include <winrt/Windows.System.h>
#include <winrt/Windows.UI.h>
#include <winrt/Windows.UI.Core.h>
#include <winrt/Windows.UI.Text.h>
#include <winrt/Windows.UI.ViewManagement.h>
#include <winrt/Windows.UI.Xaml.h>
#include <winrt/Windows.UI.Xaml.Controls.h>
#include <winrt/Windows.UI.Xaml.Controls.Primitives.h>
#include <winrt/Windows.UI.Xaml.Input.h>
#include <winrt/Windows.UI.Xaml.Interop.h>
#include <winrt/Windows.UI.Xaml.Markup.h>
#include <winrt/Windows.UI.Xaml.Media.h>
#include <winrt/Windows.UI.Xaml.Media.Imaging.h>
#include <winrt/Windows.UI.Xaml.Shapes.h>
#include <winrt/Windows.Web.Http.h>
#include <winrt/Windows.Web.Http.Filters.h>
#include <winrt/Windows.Web.Http.Headers.h>
#include <winrt/Microsoft.UI.Xaml.Controls.h>
#include <winrt/Microsoft.UI.Xaml.XamlTypeInfo.h>

using namespace winrt;
using namespace Windows::Foundation;
using namespace Windows::UI::Xaml;

namespace muxc = Microsoft::UI::Xaml::Controls;
namespace Json = Windows::Data::Json;
namespace Http = Windows::Web::Http;
namespace Transfer = Windows::Networking::BackgroundTransfer;
namespace Storage = Windows::Storage;
using Windows::UI::Color;

namespace
{
    constexpr wchar_t api_root[] = L"https://api.retrora.org";
    constexpr wchar_t vault_resource[] = L"Retrora";

    // src/theme.rs, colour for colour.
    constexpr Color backdrop{ 255, 0, 0, 0 };
    constexpr Color surface{ 255, 14, 14, 22 };
    constexpr Color surface_high{ 255, 22, 22, 34 };
    constexpr Color royal_blue{ 255, 28, 60, 190 };
    constexpr Color royal_purple{ 255, 104, 40, 190 };
    constexpr Color royal_purple_bright{ 255, 158, 96, 255 };
    constexpr Color royal_blue_bright{ 255, 72, 130, 255 };
    constexpr Color text_color{ 255, 232, 234, 244 };
    constexpr Color text_dim{ 255, 146, 150, 176 };
    constexpr Color text_faint{ 255, 96, 100, 124 };
    constexpr Color outline{ 255, 44, 46, 70 };
    constexpr Color danger{ 255, 226, 74, 92 };
    constexpr Color danger_fill{ 255, 58, 22, 30 };
    constexpr Color danger_stroke{ 255, 120, 40, 56 };
    constexpr Color ok_green{ 255, 56, 200, 140 };
    constexpr Color white{ 255, 255, 255, 255 };
    constexpr Color black{ 255, 0, 0, 0 };
    constexpr Color transparent{ 0, 0, 0, 0 };

    /// The height of a single-line field (egui's TextEdit at body size).
    constexpr double username_height = 21;

    /// egui's body text size, which every label, button and field in the launcher uses.
    constexpr double body = 12.5;
    /// egui's `.small()` text.
    constexpr double small_text = 9.0;

    enum Page : int { MyBuilds = 0, Browse, Account, Settings, PageCount };
    constexpr wchar_t const* page_names[] = { L"My builds", L"Browse", L"Account", L"Settings" };

    /// The sidebar's game list, as on Windows.
    enum GameTab : int { Fortnite = 0, Roblox = 1, GameCount };
    constexpr wchar_t const* game_names[] = { L"Fortnite", L"Roblox" };

    // The owner's four steps (2026-10-17), as setup.rs: account, builds and game options are on the Account and Settings pages.
    // Xbox always plays on Retrora's servers (the owner, 2026-10-17), so it has no Where Retrora runs step.
    constexpr wchar_t const* setup_titles[] = { L"Welcome", L"Join the Discord", L"Ready to play" };
    constexpr int SetupSteps = 3;
    constexpr wchar_t const* discord_link = L"https://discord.gg/XUMyeP5P8Y";

    /// gameplay::Difficulty: the launcher's labels and the account service's words.
    struct Difficulty
    {
        wchar_t const* label;
        wchar_t const* word;
    };
    constexpr Difficulty difficulties[] = { { L"Easy", L"easy" }, { L"Normal", L"normal" }, { L"Hard", L"hard" }, { L"FNC Pro", L"fnc_pro" }, { L"Mixed", L"mixed" } };

    /// A build Browse offers, named as the Windows launcher names it. Two kinds:
    ///  - the 1.8.1 game files (the PC paks) that Retrora's engine plays: `files_url` is the folder
    ///    holding manifest.json and the paks;
    ///  - the Xbox builds in the catalogue the website publishes (xbox-builds.json, packaged with
    ///    the app): Xbox One and Xbox Series packages, one file each, fetched from `mirrors`. They
    ///    download, but a console in Developer Mode cannot run an Xbox package, so they are not
    ///    playable yet.
    struct Build
    {
        hstring key;       // the folder under LocalState\builds
        hstring label;     // My builds
        hstring group;     // Browse: the season heading
        hstring name;      // Browse: the build string
        hstring date;
        hstring detail;    // Browse: the engine, or which Xbox the package is for
        hstring files_url;
        std::vector<hstring> extras;  // files the engine needs besides the paks
        std::vector<hstring> mirrors; // Xbox packages: every address the file is at
        bool playable = false;
        int game = Fortnite;
    };

    Build engine_build()
    {
        Build b;
        b.key = L"1.8.1";
        b.label = L"Season 1 · 1.8.1";
        b.group = L"Chapter 1 · Season 0 & 1";
        b.name = L"1.8.1-CL-3729133";
        b.date = L"02-11-17";
        b.detail = L"UE4.16-3729133";
        b.files_url = L"https://retrora.org/gamefiles/1.8.1/";
        b.extras = { L"heights-1.8.1.bin" };
        b.playable = true;
        b.game = Fortnite;
        return b;
    }

    /// Winterfest 2023 (28.01 / Ch5S1): same PC-pak route as Season 1.
    /// `/gamefiles/28.01/` is live (manifest + heights + .pak only; IoStore ucas/utoc not hosted).
    /// Engine `open_local` mounts .pak; native Ch5 match still unfinished after download.
    Build engine_winterfest_build()
    {
        Build b;
        b.key = L"28.01";
        b.label = L"Winterfest 2023 · 28.01";
        b.group = L"Winterfest 2023";
        b.name = L"28.01-CL-30313795";
        b.date = L"14-12-23";
        b.detail = L"UE5.5-30313795";
        b.files_url = L"https://retrora.org/gamefiles/28.01/";
        b.extras = { L"heights-28.01.bin" };
        b.playable = true;
        b.game = Fortnite;
        return b;
    }

    Build engine_roblox_one_build()
    {
        Build b;
        b.key = L"roblox-xbox-2016";
        b.label = L"Roblox Xbox One · 2016 Launch";
        b.group = L"2016 · Early";
        b.name = L"Roblox Xbox One (0.235.0)";
        b.date = L"2016-01-27";
        b.detail = L"Xbox One · Retrora 3D Engine";
        b.playable = true;
        b.game = Roblox;
        return b;
    }

    Build engine_roblox_360_build()
    {
        Build b;
        b.key = L"roblox-xbox-360";
        b.label = L"Roblox Xbox 360 · Classic Demo";
        b.group = L"2015 · Late";
        b.name = L"Roblox Xbox 360 (0.205.0)";
        b.date = L"2015-11-20";
        b.detail = L"Xbox 360 · Retrora 3D Engine";
        b.playable = true;
        b.game = Roblox;
        return b;
    }

    /// A string cut down to what a file or folder name may hold.
    std::wstring safe_part(std::wstring_view text)
    {
        std::wstring out;
        for (auto c : text)
        {
            bool ok = (c >= L'0' && c <= L'9') || (c >= L'A' && c <= L'Z') || (c >= L'a' && c <= L'z') || c == L'-' || c == L'_' || c == L'.';
            out += ok ? c : L'_';
        }
        while (!out.empty() && out.front() == L'.') out.erase(out.begin());
        if (out.size() > 100) out.resize(100);
        return out;
    }

    /// The name a package is saved under: the last part of its address.
    hstring file_name_of(hstring const& url)
    {
        std::wstring_view address = url;
        auto cut = address.find_first_of(L"?#");
        if (cut != std::wstring_view::npos) address = address.substr(0, cut);
        auto slash = address.rfind(L'/');
        auto name = safe_part(slash == std::wstring_view::npos ? address : address.substr(slash + 1));
        return name.empty() ? hstring(L"package.xvc") : hstring(name);
    }

    hstring generation_name(std::wstring_view platform)
    {
        if (platform == L"xbox_series") return L"Xbox Series X|S";
        if (platform == L"xbox_one") return L"Xbox One";
        if (platform == L"xbox_360") return L"Xbox 360";
        return hstring(platform);
    }

    // JSON reads that never throw: the service's answers are data, and a missing field is an empty one.
    Json::IJsonValue field(Json::JsonObject const& object, wchar_t const* key)
    {
        if (!object || !object.HasKey(key)) return nullptr;
        return object.Lookup(key);
    }

    hstring str(Json::JsonObject const& object, wchar_t const* key)
    {
        auto value = field(object, key);
        return value && value.ValueType() == Json::JsonValueType::String ? value.GetString() : hstring{};
    }

    double num(Json::JsonObject const& object, wchar_t const* key)
    {
        auto value = field(object, key);
        return value && value.ValueType() == Json::JsonValueType::Number ? value.GetNumber() : 0.0;
    }

    bool flag(Json::JsonObject const& object, wchar_t const* key)
    {
        auto value = field(object, key);
        return value && value.ValueType() == Json::JsonValueType::Boolean && value.GetBoolean();
    }

    Json::JsonArray arr(Json::JsonObject const& object, wchar_t const* key)
    {
        auto value = field(object, key);
        return value && value.ValueType() == Json::JsonValueType::Array ? value.GetArray() : Json::JsonArray{};
    }

    Json::JsonObject obj(Json::IJsonValue const& value)
    {
        return value && value.ValueType() == Json::JsonValueType::Object ? value.GetObject() : Json::JsonObject{ nullptr };
    }

    int status_of(Json::JsonObject const& answer)
    {
        return static_cast<int>(num(answer, L"_status"));
    }

    hstring problem_of(Json::JsonObject const& answer)
    {
        if (!str(answer, L"_network").empty()) return L"Could not reach Retrora. Check the console's internet connection.";
        auto message = str(obj(field(answer, L"error")), L"message");
        if (message.empty()) message = str(answer, L"message");
        if (message.empty()) message = L"The Retrora service answered " + to_hstring(status_of(answer)) + L".";
        return message;
    }

    std::wstring lower(std::wstring_view text)
    {
        std::wstring out(text);
        for (auto& c : out) c = static_cast<wchar_t>(towlower(c));
        return out;
    }

    std::wstring trimmed(std::wstring_view text)
    {
        std::wstring out(text);
        while (!out.empty() && iswspace(out.back())) out.pop_back();
        while (!out.empty() && iswspace(out.front())) out.erase(out.begin());
        return out;
    }

    bool safe_file_name(std::wstring_view name)
    {
        if (name.empty() || name.size() > 128 || name.front() == L'.') return false;
        for (auto c : name)
        {
            bool ok = (c >= L'0' && c <= L'9') || (c >= L'A' && c <= L'Z') || (c >= L'a' && c <= L'z') || c == L'-' || c == L'_' || c == L'.';
            if (!ok) return false;
        }
        return true;
    }

    /// download::bytes on Windows: 1024-based, one decimal.
    hstring bytes(uint64_t n)
    {
        wchar_t const* units[] = { L"B", L"KB", L"MB", L"GB", L"TB" };
        double value = static_cast<double>(n);
        int unit = 0;
        while (value >= 1024.0 && unit < 4)
        {
            value /= 1024.0;
            ++unit;
        }
        wchar_t buffer[40]{};
        if (unit == 0) swprintf_s(buffer, L"%llu B", static_cast<unsigned long long>(n));
        else swprintf_s(buffer, L"%.1f %s", value, units[unit]);
        return buffer;
    }

    /// `1 build`, `2 builds` (count_noun on Windows).
    hstring count_noun(uint32_t n, wchar_t const* noun)
    {
        return to_hstring(n) + L" " + noun + (n == 1 ? L"" : L"s");
    }

    std::string utf8(std::wstring_view text)
    {
        if (text.empty()) return {};
        int size = WideCharToMultiByte(CP_UTF8, 0, text.data(), static_cast<int>(text.size()), nullptr, 0, nullptr, nullptr);
        std::string out(size, '\0');
        WideCharToMultiByte(CP_UTF8, 0, text.data(), static_cast<int>(text.size()), out.data(), size, nullptr, nullptr);
        return out;
    }

    hstring wide(std::string_view text)
    {
        if (text.empty()) return {};
        int size = MultiByteToWideChar(CP_UTF8, 0, text.data(), static_cast<int>(text.size()), nullptr, 0);
        std::wstring out(size, L'\0');
        MultiByteToWideChar(CP_UTF8, 0, text.data(), static_cast<int>(text.size()), out.data(), size);
        return hstring(out);
    }

    // ------------------------------------------------------------------ the launcher's look (theme.rs)

    Media::SolidColorBrush brush(Color color)
    {
        return Media::SolidColorBrush(color);
    }

    /// `accent.gamma_multiply(amount)` painted over `under`, which is how egui draws a pill.
    Color over(Color accent, double amount, Color under)
    {
        auto mix = [amount](uint8_t a, uint8_t b) { return static_cast<uint8_t>(a * amount + b * (1.0 - amount)); };
        return Color{ 255, mix(accent.R, under.R), mix(accent.G, under.G), mix(accent.B, under.B) };
    }

    /// egui's default proportional face, which is what the Windows launcher draws every word in.
    Media::FontFamily ui_font()
    {
        return Media::FontFamily(L"ms-appx:///Assets/Ubuntu-Light.ttf#Ubuntu Light");
    }

    Controls::TextBlock text(hstring const& content, double size, Color color)
    {
        Controls::TextBlock block;
        block.Text(content);
        block.FontFamily(ui_font());
        block.FontSize(size);
        block.Foreground(brush(color));
        block.TextWrapping(TextWrapping::Wrap);
        return block;
    }

    /// theme::label: a section label rather than a value.
    Controls::TextBlock label(hstring const& content) { return text(content, 11, text_faint); }
    /// theme::muted: explanatory text.
    Controls::TextBlock muted(hstring const& content, double size = body) { return text(content, size, text_dim); }
    /// theme::heading: a section inside a page.
    Controls::TextBlock heading(hstring const& content) { return text(content, 19, royal_purple_bright); }
    /// A plain egui label.
    Controls::TextBlock words(hstring const& content) { return text(content, body, text_color); }

    Controls::TextBlock centred(Controls::TextBlock block)
    {
        block.VerticalAlignment(VerticalAlignment::Center);
        return block;
    }

    /// Colours a button, including the states the XAML template would otherwise take from the system
    /// theme. egui keeps a button's fill when it is hovered or pressed and brightens its outline.
    void style_button(Controls::Control const& control, Color fill, Color stroke, Color fg, Color hover_stroke = royal_blue_bright)
    {
        control.Background(brush(fill));
        control.BorderBrush(brush(stroke));
        control.Foreground(brush(fg));
        auto resources = control.Resources();
        auto set = [&](wchar_t const* key, Color color) { resources.Insert(box_value(key), brush(color)); };
        set(L"ButtonBackground", fill);
        set(L"ButtonBackgroundPointerOver", fill);
        set(L"ButtonBackgroundPressed", fill);
        set(L"ButtonBackgroundDisabled", surface_high);
        set(L"ButtonBorderBrush", stroke);
        set(L"ButtonBorderBrushPointerOver", hover_stroke);
        set(L"ButtonBorderBrushPressed", hover_stroke);
        set(L"ButtonBorderBrushDisabled", surface_high);
        set(L"ButtonForeground", fg);
        set(L"ButtonForegroundPointerOver", fg);
        set(L"ButtonForegroundPressed", fg);
        set(L"ButtonForegroundDisabled", text_faint);
    }

    Controls::Button button(hstring const& caption, Color fill, Color stroke, Color fg, double min_width = 96, double min_height = 28)
    {
        Controls::Button b;
        b.Content(box_value(caption));
        b.FontFamily(ui_font());
        b.FontSize(body);
        b.Padding(Thickness{ 14, 3, 14, 4 });
        b.MinWidth(min_width);
        b.MinHeight(min_height);
        b.BorderThickness(Thickness{ 1, 1, 1, 1 });
        b.CornerRadius(CornerRadius{ 6, 6, 6, 6 });
        b.VerticalAlignment(VerticalAlignment::Center);
        style_button(b, fill, stroke, fg);
        return b;
    }

    /// theme::primary: royal blue, white label.
    Controls::Button primary(hstring const& caption) { return button(caption, royal_blue, outline, white); }
    /// theme::secondary: quieter than primary.
    Controls::Button secondary(hstring const& caption) { return button(caption, surface_high, outline, text_color); }
    /// egui's own `ui.button`.
    Controls::Button plain(hstring const& caption) { return button(caption, surface, outline, text_color, 40, 26); }
    /// egui's `ui.small_button`.
    Controls::Button small_button(hstring const& caption)
    {
        auto b = button(caption, surface, outline, text_color, 0, 18);
        b.Padding(Thickness{ 4, 0, 4, 1 });
        return b;
    }
    /// theme::danger: a destructive action never looks like adding something.
    Controls::Button danger_button(hstring const& caption) { return button(caption, danger_fill, danger_stroke, text_color); }

    /// theme::segment: one of a row of exclusive choices; the chosen one filled.
    void set_segment(Controls::Button const& b, bool selected)
    {
        style_button(b, selected ? royal_blue : surface_high, selected ? royal_blue_bright : outline, selected ? white : text_dim);
    }

    Controls::Button segment(hstring const& caption, bool selected)
    {
        auto b = button(caption, surface_high, outline, text_dim, 84, 28);
        set_segment(b, selected);
        return b;
    }

    /// Text fields, combo boxes and sliders in the launcher's colours.
    void style_field(Controls::Control const& control)
    {
        control.FontFamily(ui_font());
        control.FontSize(body);
        control.Background(brush(surface_high));
        control.BorderBrush(brush(outline));
        control.BorderThickness(Thickness{ 1, 1, 1, 1 });
        control.Foreground(brush(text_color));
        auto resources = control.Resources();
        auto set = [&](wchar_t const* key, Color color) { resources.Insert(box_value(key), brush(color)); };
        for (auto state : { L"", L"PointerOver", L"Focused", L"Disabled" })
        {
            set((std::wstring(L"TextControlBackground") + state).c_str(), surface_high);
            set((std::wstring(L"TextControlBorderBrush") + state).c_str(), std::wstring_view(state) == L"Focused" ? royal_blue_bright : outline);
            set((std::wstring(L"TextControlForeground") + state).c_str(), text_color);
            set((std::wstring(L"TextControlPlaceholderForeground") + state).c_str(), text_dim);
            set((std::wstring(L"ComboBoxBackground") + state).c_str(), surface_high);
            set((std::wstring(L"ComboBoxBorderBrush") + state).c_str(), outline);
            set((std::wstring(L"ComboBoxForeground") + state).c_str(), text_color);
        }
        set(L"ComboBoxDropDownBackground", surface);
        set(L"ComboBoxDropDownBorderBrush", outline);
        set(L"ComboBoxItemForeground", text_color);
        set(L"ComboBoxItemBackgroundSelected", royal_blue);
        set(L"ComboBoxItemForegroundSelected", white);
        set(L"TextControlSelectionHighlightColor", royal_blue);
    }

    void style_slider(Controls::Slider const& slider)
    {
        slider.Width(180);
        slider.IsThumbToolTipEnabled(false);
        slider.VerticalAlignment(VerticalAlignment::Center);
        auto resources = slider.Resources();
        auto set = [&](wchar_t const* key, Color color) { resources.Insert(box_value(key), brush(color)); };
        for (auto state : { L"", L"PointerOver", L"Pressed" })
        {
            set((std::wstring(L"SliderTrackFill") + state).c_str(), surface_high);
            set((std::wstring(L"SliderTrackValueFill") + state).c_str(), royal_blue);
            set((std::wstring(L"SliderThumbBackground") + state).c_str(), text_color);
        }
    }

    /// theme::card: the standard surface for a build row or a group of settings.
    Controls::Border card(UIElement const& child, Thickness padding = Thickness{ 14, 14, 14, 14 })
    {
        Controls::Border border;
        border.Background(brush(surface));
        border.BorderBrush(brush(outline));
        border.BorderThickness(Thickness{ 1, 1, 1, 1 });
        border.Padding(padding);
        border.CornerRadius(CornerRadius{ 8, 8, 8, 8 });
        border.Child(child);
        return border;
    }

    /// theme::pill: a small state, e.g. who is signed in.
    Controls::Border pill(hstring const& caption, Color accent)
    {
        Controls::Border border;
        border.Background(brush(over(accent, 0.22, surface)));
        border.BorderBrush(brush(over(accent, 0.55, surface)));
        border.BorderThickness(Thickness{ 1, 1, 1, 1 });
        border.CornerRadius(CornerRadius{ 9, 9, 9, 9 });
        border.Padding(Thickness{ 7, 0, 7, 0 });
        border.Height(38);
        border.VerticalAlignment(VerticalAlignment::Top);
        border.Margin(Thickness{ 0, 2, 0, 0 });
        border.Child(centred(text(caption, 11, accent)));
        return border;
    }

    Controls::StackPanel column(double spacing)
    {
        Controls::StackPanel panel;
        panel.Spacing(spacing);
        return panel;
    }

    Controls::StackPanel row(double spacing)
    {
        Controls::StackPanel panel;
        panel.Orientation(Controls::Orientation::Horizontal);
        panel.Spacing(spacing);
        return panel;
    }

    Controls::Grid columns(std::initializer_list<GridLength> widths)
    {
        Controls::Grid grid;
        for (auto width : widths)
        {
            Controls::ColumnDefinition definition;
            definition.Width(width);
            grid.ColumnDefinitions().Append(definition);
        }
        return grid;
    }

    Controls::Grid rows(std::initializer_list<GridLength> heights)
    {
        Controls::Grid grid;
        for (auto height : heights)
        {
            Controls::RowDefinition definition;
            definition.Height(height);
            grid.RowDefinitions().Append(definition);
        }
        return grid;
    }

    GridLength star(double n = 1) { return GridLengthHelper::FromValueAndType(n, GridUnitType::Star); }
    GridLength autosize() { return GridLengthHelper::Auto(); }
    GridLength pixels(double n) { return GridLengthHelper::FromPixels(n); }

    /// An egui `Ui` laid out top to bottom: 8 between widgets (item_spacing), and `space` for egui's
    /// `add_space`, which comes on top of it.
    struct Flow
    {
        Controls::StackPanel panel;

        Flow() = default;
        explicit Flow(Controls::StackPanel const& existing) : panel(existing) {}

        Flow& add(UIElement const& item)
        {
            if (auto element = item.try_as<FrameworkElement>())
            {
                auto margin = element.Margin();
                margin.Bottom = 8;
                element.Margin(margin);
            }
            panel.Children().Append(item);
            return *this;
        }

        Flow& space(double height)
        {
            Controls::Border gap;
            gap.Height(height);
            panel.Children().Append(gap);
            return *this;
        }

        /// theme::rule: a 1-pixel line in the outline colour, then 8 more.
        Flow& rule()
        {
            Controls::Border line;
            line.Height(1);
            line.Background(brush(outline));
            add(line);
            return space(8);
        }
    };

    /// theme::empty_state: a centred message for a page with nothing in it yet.
    void empty_state(Flow& flow, hstring const& message, hstring const& action)
    {
        flow.space(48);
        auto inside = column(12);
        auto first = muted(message);
        first.HorizontalAlignment(HorizontalAlignment::Center);
        first.TextAlignment(TextAlignment::Center);
        auto second = label(action);
        second.HorizontalAlignment(HorizontalAlignment::Center);
        second.TextAlignment(TextAlignment::Center);
        inside.Children().Append(first);
        inside.Children().Append(second);
        auto box = card(inside, Thickness{ 28, 20, 28, 20 });
        box.MinHeight(114);
        flow.add(box);
        flow.space(48);
    }

    /// egui's ProgressBar: royal blue on the backdrop, rounded at both ends.
    Controls::Grid progress_bar()
    {
        auto bar = columns({ star(0.0001), star(1) });
        bar.Height(14);
        Controls::Border track;
        track.Background(brush(backdrop));
        track.CornerRadius(CornerRadius{ 7, 7, 7, 7 });
        Controls::Grid::SetColumnSpan(track, 2);
        bar.Children().Append(track);
        Controls::Border fill;
        fill.Background(brush(royal_blue));
        fill.CornerRadius(CornerRadius{ 7, 7, 7, 7 });
        bar.Children().Append(fill);
        return bar;
    }

    void set_progress(Controls::Grid const& bar, double fraction)
    {
        fraction = std::clamp(fraction, 0.0, 1.0);
        bar.ColumnDefinitions().GetAt(0).Width(star(std::max(fraction, 0.0001)));
        bar.ColumnDefinitions().GetAt(1).Width(star(std::max(1.0 - fraction, 0.0001)));
    }

    // ------------------------------------------------------------------ the real 1.8.1 client's lobby controls

    Media::FontFamily game_font() { return Media::FontFamily(L"Segoe UI"); }

    Controls::TextBlock game_text(hstring const& content, double size, Color color, bool bold = true)
    {
        Controls::TextBlock block;
        block.Text(content);
        block.FontFamily(game_font());
        block.FontSize(size);
        block.Foreground(brush(color));
        block.FontWeight(bold ? Windows::UI::Text::FontWeights::SemiBold() : Windows::UI::Text::FontWeights::Normal());
        return block;
    }

    void place(Controls::Canvas const& canvas, UIElement const& item, double left, double top)
    {
        Controls::Canvas::SetLeft(item, left);
        Controls::Canvas::SetTop(item, top);
        canvas.Children().Append(item);
    }

    /// One of the lobby's arrow selectors (Match Type, Squad Fill): a box with the choice between two arrows.
    Controls::Grid selector(hstring const& choice, Color fill, Color arrows, Color caption)
    {
        auto box = columns({ pixels(30), star(), pixels(30) });
        box.Width(167);
        box.Height(37);
        box.Background(brush(fill));
        auto left = game_text(L"◀", 15, arrows, false);
        auto right = game_text(L"▶", 15, arrows, false);
        auto middle = game_text(choice, 20, caption);
        for (auto [item, column_index] : { std::pair{ left, 0 }, std::pair{ middle, 1 }, std::pair{ right, 2 } })
        {
            item.HorizontalAlignment(HorizontalAlignment::Center);
            item.VerticalAlignment(VerticalAlignment::Center);
            Controls::Grid::SetColumn(item, column_index);
            box.Children().Append(item);
        }
        return box;
    }

    // ------------------------------------------------------------------ the engine

    /// retrora_engine.dll, Retrora's engine (xbox/engine): reads a build's paks and draws into the
    /// swap chain panel. Every call happens on the UI thread.
    struct Engine
    {
        using start_fn = int32_t(__cdecl*)(void* panel, uint32_t width, uint32_t height, char const* build_dir, char const* settings, char* error, uint32_t error_len);
        using frame_fn = int32_t(__cdecl*)(double dt, float const* axes, float const* buttons);
        using resize_fn = void(__cdecl*)(uint32_t width, uint32_t height);
        using query_fn = uint32_t(__cdecl*)(char const* what, char* out, uint32_t out_len);
        using command_fn = int32_t(__cdecl*)(char const* json, char* out, uint32_t out_len);
        using stop_fn = void(__cdecl*)();

        HMODULE module = nullptr;
        start_fn start = nullptr;
        frame_fn frame = nullptr;
        resize_fn resize = nullptr;
        query_fn query = nullptr;
        command_fn command = nullptr;
        stop_fn stop = nullptr;

        bool load()
        {
            if (module) return true;
            module = LoadPackagedLibrary(L"retrora_engine.dll", 0);
            if (!module) return false;
            start = reinterpret_cast<start_fn>(GetProcAddress(module, "retrora_engine_start"));
            frame = reinterpret_cast<frame_fn>(GetProcAddress(module, "retrora_engine_frame"));
            resize = reinterpret_cast<resize_fn>(GetProcAddress(module, "retrora_engine_resize"));
            query = reinterpret_cast<query_fn>(GetProcAddress(module, "retrora_engine_query"));
            command = reinterpret_cast<command_fn>(GetProcAddress(module, "retrora_engine_command"));
            stop = reinterpret_cast<stop_fn>(GetProcAddress(module, "retrora_engine_stop"));
            return start && frame && resize && query && command && stop;
        }

        std::string ask(char const* what) const
        {
            std::string out(4096, '\0');
            auto needed = query(what, out.data(), static_cast<uint32_t>(out.size()));
            if (needed > out.size())
            {
                out.assign(needed, '\0');
                needed = query(what, out.data(), static_cast<uint32_t>(out.size()));
            }
            out.resize(std::min<size_t>(needed, out.size()));
            return out;
        }

        std::string run(std::string const& json) const
        {
            std::string out(1024, '\0');
            auto code = command(json.c_str(), out.data(), static_cast<uint32_t>(out.size()));
            out.resize(strnlen(out.c_str(), out.size()));
            return code == 0 ? std::string{} : (out.empty() ? std::string("the engine refused the command") : out);
        }
    };
}

struct App : ApplicationT<App, Markup::IXamlMetadataProvider>
{
    App()
    {
        RequiresPointerMode(ApplicationRequiresPointerMode::WhenRequested);
    }

    Markup::IXamlType GetXamlType(Interop::TypeName const& type) { return provider().GetXamlType(type); }
    Markup::IXamlType GetXamlType(hstring const& name) { return provider().GetXamlType(name); }
    com_array<Markup::XmlnsDefinition> GetXmlnsDefinitions() { return provider().GetXmlnsDefinitions(); }

    void OnLaunched(Windows::ApplicationModel::Activation::LaunchActivatedEventArgs const&)
    {
        auto window = Window::Current();
        if (window.Content())
        {
            window.Activate();
            return;
        }

        try
        {
            Resources().MergedDictionaries().Append(muxc::XamlControlsResources());
            // The launcher's typeface for every control, as egui draws it on Windows.
            Resources().Insert(box_value(L"ContentControlThemeFontFamily"), ui_font());

            auto view = Windows::UI::ViewManagement::ApplicationView::GetForCurrentView();
            view.SetDesiredBoundsMode(Windows::UI::ViewManagement::ApplicationViewBoundsMode::UseCoreWindow);
#ifdef RETRORA_UI_PREVIEW
            Windows::UI::ViewManagement::ApplicationView::PreferredLaunchViewSize(Size{ 980, 640 });
            Windows::UI::ViewManagement::ApplicationView::PreferredLaunchWindowingMode(Windows::UI::ViewManagement::ApplicationViewWindowingMode::PreferredLaunchViewSize);
#else
            Windows::UI::ViewManagement::ApplicationView::PreferredLaunchWindowingMode(Windows::UI::ViewManagement::ApplicationViewWindowingMode::FullScreen);
            view.TryEnterFullScreenMode();
#endif

            Windows::UI::Core::SystemNavigationManager::GetForCurrentView().BackRequested(
                [this](auto&&, Windows::UI::Core::BackRequestedEventArgs const& args) {
                    // B on the controller. The launcher never quits on B; the Xbox button leaves it.
                    args.Handled(true);
                    go_back();
                });

            auto filter = Http::Filters::HttpBaseProtocolFilter();
            filter.CacheControl().ReadBehavior(Http::Filters::HttpCacheReadBehavior::MostRecent);
            client_ = Http::HttpClient(filter);

            window.Content(build_page());
        }
        catch (hresult_error const& error)
        {
            auto failed = text(L"Retrora could not start: " + error.message(), 24, white);
            failed.Margin(Thickness{ 48, 48, 48, 48 });
            window.Content(failed);
        }
        window.Activate();
        if (root_) boot();
    }

private:
    Microsoft::UI::Xaml::XamlTypeInfo::XamlControlsXamlMetaDataProvider provider_{ nullptr };
    Http::HttpClient client_{ nullptr };

    Microsoft::UI::Xaml::XamlTypeInfo::XamlControlsXamlMetaDataProvider& provider()
    {
        if (!provider_) provider_ = Microsoft::UI::Xaml::XamlTypeInfo::XamlControlsXamlMetaDataProvider();
        return provider_;
    }

    // Session. The refresh token is the durable part and lives in the credential vault.
    hstring access_;
    hstring refresh_;
    hstring user_;

    // Shell.
    Controls::Grid root_{ nullptr };
    Controls::Grid shell_{ nullptr };
    std::vector<Controls::Button> nav_;
    std::vector<Controls::Button> game_nav_;
    std::vector<UIElement> pages_;
    std::vector<Controls::Control> page_focus_;
    int page_ = MyBuilds;
    int game_tab_ = Fortnite;
    Controls::StackPanel header_pills_{ nullptr };
    Controls::TextBlock side_user_{ nullptr };
    Controls::TextBlock side_count_{ nullptr };
    Controls::Button update_button_{ nullptr };
    Controls::TextBlock manual_note_{ nullptr };
    hstring update_url_;
    std::vector<hstring> update_dependencies_;
    Controls::TextBlock status_bar_{ nullptr };
    Controls::TextBlock status_jobs_{ nullptr };

    // The first-run setup (src/setup.rs).
    Controls::Grid setup_{ nullptr };
    Controls::StackPanel setup_progress_{ nullptr };
    Controls::TextBlock setup_title_{ nullptr };
    Controls::StackPanel setup_body_{ nullptr };
    Controls::Button setup_back_{ nullptr };
    Controls::Button setup_next_{ nullptr };
    Controls::Button setup_skip_{ nullptr };
    Controls::TextBlock setup_status_{ nullptr };
    Controls::TextBox setup_user_{ nullptr };
    Controls::PasswordBox setup_pass_{ nullptr };
    int setup_step_ = -1;
    bool setup_then_browse_ = false;

    // My builds.
    Controls::StackPanel library_rows_{ nullptr };
    Controls::TextBlock stat_builds_{ nullptr };
    Controls::TextBlock stat_downloading_{ nullptr };
    Controls::TextBlock stat_running_{ nullptr };
    Controls::TextBlock stat_game_{ nullptr };

    // Browse.
    std::vector<Build> builds_{ engine_build(), engine_winterfest_build(), engine_roblox_one_build(), engine_roblox_360_build() };
    std::vector<Controls::Button> browse_games_;
    Controls::TextBox search_{ nullptr };
    Controls::Button search_clear_{ nullptr };
    Controls::TextBlock season_label_{ nullptr };
    Controls::Border season_frame_{ nullptr };
    Controls::ComboBox season_{ nullptr };
    Controls::StackPanel browse_rows_{ nullptr };
    Controls::Grid progress_bar_{ nullptr };
    Controls::TextBlock progress_text_{ nullptr };
    Controls::TextBlock progress_speed_{ nullptr };
    std::vector<std::wstring> season_groups_;
    int season_choice_ = 0;
    bool filling_seasons_ = false;

    // Downloading (one build at a time, one file at a time).
    hstring downloading_;
    uint64_t download_done_ = 0;
    uint64_t download_total_ = 0;
    uint64_t download_current_ = 0;
    uint64_t download_extra_total_ = 0;
    bool download_cancelled_ = false;
    bool download_paused_ = false;
    hstring download_failed_;
    hstring download_reason_;
    Transfer::DownloadOperation download_operation_{ nullptr };
    IAsyncOperationWithProgress<Transfer::DownloadOperation, Transfer::DownloadOperation> download_op_{ nullptr };
    uint64_t speed_at_ = 0;
    uint64_t speed_bytes_ = 0;
    double speed_ = 0;

    // Account.
    Controls::TextBox username_{ nullptr };
    /// A friend's code from their PC's Play with friends page: matches then go to that PC's server through the relay.
    hstring friend_code_;
    Controls::TextBox friend_box_{ nullptr };
    Controls::TextBlock friend_state_{ nullptr };
    Controls::PasswordBox password_{ nullptr };
    Controls::Button signin_button_{ nullptr };
    Controls::Button register_button_{ nullptr };
    Controls::StackPanel account_state_{ nullptr };
    bool busy_ = false;
    bool dialog_open_ = false;

    // Settings.
    std::vector<Controls::Button> settings_tabs_;
    std::vector<UIElement> settings_panels_;
    int settings_tab_ = 0;
    /// Versions the published list (retrora.org/downloads/compat.json, as on Windows) marks compatible on Xbox.
    std::vector<std::wstring> compat_versions_;
    /// Settings > Fortnite kept with the account (`/api/v1/me/gameplay`), as Windows and iOS show them, and the views that
    /// redraw when it changes.
    Json::JsonObject gameplay_{ nullptr };
    /// Chosen before signing in: sent to the account at sign-in.
    bool gameplay_pending_ = false;
    /// Settings > Launcher, as on Windows: what happens after Play (the Xbox always plays on Retrora's servers).
    /// Settings > Fortnite: bots on or off.
    hstring after_play_{ L"stay" };
    bool bots_on_ = true;
    Controls::TextBlock after_play_text_{ nullptr };
    std::vector<Controls::Button> after_play_buttons_;
    Controls::StackPanel friends_body_{ nullptr };
    std::vector<Controls::Button> bots_switch_;
    UIElement bots_count_row_{ nullptr };
    std::vector<std::function<void()>> gameplay_views_;
    Controls::Slider sensitivity_{ nullptr };
    Controls::Slider view_distance_{ nullptr };
    Controls::Slider bots_{ nullptr };
    Controls::Slider difficulty_{ nullptr };
    Controls::TextBlock sensitivity_value_{ nullptr };
    Controls::TextBlock view_value_{ nullptr };
    Controls::TextBlock bots_value_{ nullptr };
    Controls::TextBlock difficulty_value_{ nullptr };
    Controls::Button invert_off_{ nullptr };
    Controls::Button invert_on_{ nullptr };
    std::vector<Controls::Button> bot_sync_buttons_;
    DispatcherTimer bots_upload_{ nullptr };
    bool invert_y_ = false;
    bool applying_ = false;
    bool bots_syncing_ = false;
    hstring bots_account_;

    // The game.
    Engine engine_;
    Controls::Grid game_{ nullptr };
    Controls::SwapChainPanel panel_{ nullptr };
    Controls::StackPanel loading_{ nullptr };
    Controls::TextBlock loading_text_{ nullptr };
    Controls::Grid lobby_{ nullptr };
    Controls::TextBlock lobby_name_{ nullptr };
    Controls::Button lobby_play_{ nullptr };
    Controls::TextBlock lobby_play_caption_{ nullptr };
    Controls::TextBlock lobby_ready_{ nullptr };
    Controls::StackPanel matchmaking_{ nullptr };
    Controls::TextBlock matchmaking_text_{ nullptr };
    Controls::Button lobby_friends_{ nullptr };
    Controls::TextBlock lobby_friends_count_{ nullptr };
    Controls::Border friends_panel_{ nullptr };
    Controls::StackPanel friends_list_{ nullptr };
    Controls::TextBox friend_name_{ nullptr };
    Controls::TextBlock friends_status_{ nullptr };
    Controls::Button friend_add_{ nullptr };
    DispatcherTimer heartbeat_{ nullptr };
    /// Play was pressed and the match socket has not welcomed the player yet.
    bool joining_ = false;
    /// The match being played is the shared online one, not a solo match against bots.
    bool online_ = false;
    int64_t join_started_ = 0;
    bool friends_busy_ = false;
    Controls::Grid hud_{ nullptr };
    Controls::TextBlock hud_health_{ nullptr };
    Controls::TextBlock hud_shield_{ nullptr };
    Controls::TextBlock hud_weapon_{ nullptr };
    Controls::TextBlock hud_left_{ nullptr };
    Controls::TextBlock hud_storm_{ nullptr };
    Controls::TextBlock hud_prompt_{ nullptr };
    Controls::StackPanel pause_{ nullptr };
    Controls::Button pause_resume_{ nullptr };
    Controls::StackPanel ended_{ nullptr };
    Controls::TextBlock ended_text_{ nullptr };
    Controls::Button ended_back_{ nullptr };
    Controls::TextBlock game_error_{ nullptr };
    event_token rendering_{};
    bool playing_ = false;
    bool playing_roblox_ = false;
    bool in_match_ = false;
    bool paused_ = false;
    bool menu_held_ = false;
    int64_t last_tick_ = 0;
    uint64_t frame_count_ = 0;

    // ------------------------------------------------------------------ the window (main.rs, App::ui)

    UIElement build_page()
    {
        root_ = Controls::Grid();
        root_.Background(brush(backdrop));
        root_.KeyDown([this](auto&&, Input::KeyRoutedEventArgs const& args) { on_key(args); });

        shell_ = rows({ autosize(), star(), autosize() });
        shell_.Children().Append(build_header());

        auto body = columns({ pixels(196), star() });
        Controls::Grid::SetRow(body, 1);
        body.Children().Append(build_sidebar());

        // Held to a readable width and centred, so a row of build details does not stretch the
        // length of a wide screen (CONTENT_WIDTH on Windows).
        Controls::Grid content;
        content.Background(brush(backdrop));
        content.Padding(Thickness{ 18, 18, 18, 18 });
        Controls::Grid::SetColumn(content, 1);
        Controls::Grid host;
        host.MaxWidth(940);
        pages_ = { build_library(), build_browse(), build_account(), build_settings() };
        load_compat();
        load_app_update();
        for (auto& page : pages_)
        {
            page.Visibility(Visibility::Collapsed);
            host.Children().Append(page);
        }
        content.Children().Append(host);
        body.Children().Append(content);
        shell_.Children().Append(body);
        shell_.Children().Append(build_status_bar());
        root_.Children().Append(shell_);

        root_.Children().Append(build_setup());
        root_.Children().Append(build_game());
        return root_;
    }

    /// The header: the badge, the wordmark over its attribution, and on the right who is signed in.
    UIElement build_header()
    {
        Controls::Border header;
        header.Background(brush(surface));
        header.BorderBrush(brush(outline));
        header.BorderThickness(Thickness{ 0, 0, 0, 1 });
        header.Padding(Thickness{ 12, 6, 12, 6 });
        header.Height(69);
        auto grid = columns({ autosize(), star(), autosize() });

        auto brand = row(13);
        brand.VerticalAlignment(VerticalAlignment::Top);
        Controls::Image logo;
        logo.Source(Media::Imaging::BitmapImage(Uri(L"ms-appx:///Assets/Logo.png")));
        logo.Width(30);
        logo.Height(30);
        logo.VerticalAlignment(VerticalAlignment::Center);
        brand.Children().Append(logo);
        auto lockup = column(0);
        lockup.VerticalAlignment(VerticalAlignment::Center);
        lockup.Children().Append(text(L"RETRORA", 23, royal_purple_bright));
        lockup.Children().Append(label(L"BY NAVURYX"));
        brand.Children().Append(lockup);
        grid.Children().Append(brand);

        header_pills_ = row(8);
        header_pills_.VerticalAlignment(VerticalAlignment::Top);
        Controls::Grid::SetColumn(header_pills_, 2);
        grid.Children().Append(header_pills_);
        header.Child(grid);
        return header;
    }

    /// Navigation down the side: LIBRARY's four pages, then the GAME list, and at the bottom who
    /// is playing and how many builds are installed.
    UIElement build_sidebar()
    {
        Controls::Border side;
        side.Background(brush(surface));
        side.BorderBrush(brush(outline));
        side.BorderThickness(Thickness{ 1, 0, 1, 1 });
        side.Padding(Thickness{ 14, 14, 14, 14 });
        auto grid = rows({ star(), autosize() });

        Flow nav;
        nav.add(label(L"LIBRARY"));
        nav.space(4);
        for (int i = 0; i < PageCount; ++i)
        {
            auto item = nav_row(page_names[i]);
            item.Click([this, i](auto&&, auto&&) { show_page(i); });
            nav.add(item);
            nav_.push_back(item);
        }
        nav.space(18);
        nav.add(label(L"GAME"));
        nav.space(4);
        for (int i = 0; i < GameCount; ++i)
        {
            auto item = nav_row(game_names[i]);
            item.Click([this, i](auto&&, auto&&) { choose_game(i); });
            nav.add(item);
            game_nav_.push_back(item);
        }
        grid.Children().Append(nav.panel);

        Flow who;
        // Join the Discord, always one click away (as on Windows), then the launcher's version where the account name was.
        auto discord = secondary(L"Join the Discord");
        discord.HorizontalAlignment(HorizontalAlignment::Stretch);
        discord.Click([](auto&&, auto&&) { Windows::System::Launcher::LaunchUriAsync(Uri(discord_link)); });
        who.add(discord);
#ifndef RETRORA_NO_REMOTE_UPDATES
        // Shown once `load_app_update` finds a newer Retrora for Xbox.
        update_button_ = primary(L"Update Retrora");
        update_button_.HorizontalAlignment(HorizontalAlignment::Stretch);
        update_button_.Visibility(Visibility::Collapsed);
        update_button_.Click([this](auto&&, auto&&) { install_app_update(); });
        who.add(update_button_);
#else
        // Retrora Manual Update says so, and where a new version comes from; `load_app_update` says when one is out.
        manual_note_ = muted(L"Manual updates: this app checks at start and says here when a new version is out.");
        who.add(manual_note_);
#endif
        who.rule();
        auto v = Windows::ApplicationModel::Package::Current().Id().Version();
        side_user_ = label(L"RETRORA " + to_hstring(v.Major) + L"." + to_hstring(v.Minor) + L"." + to_hstring(v.Build));
        side_count_ = muted(L"");
        who.add(side_user_);
        side_count_.Margin(Thickness{ 0, 0, 0, 0 });
        who.panel.Children().Append(side_count_);
        Controls::Grid::SetRow(who.panel, 1);
        grid.Children().Append(who.panel);
        side.Child(grid);
        return side;
    }

    Controls::Button nav_row(hstring const& name)
    {
        Controls::Button item;
        item.Content(box_value(name));
        item.FontFamily(ui_font());
        item.FontSize(body);
        item.HorizontalAlignment(HorizontalAlignment::Stretch);
        item.HorizontalContentAlignment(HorizontalAlignment::Center);
        item.MinHeight(30);
        item.Padding(Thickness{ 8, 4, 8, 5 });
        item.CornerRadius(CornerRadius{ 6, 6, 6, 6 });
        item.BorderThickness(Thickness{ 0, 0, 0, 0 });
        item.Margin(Thickness{ 0, 0, 3, 0 });
        set_nav(item, false);
        return item;
    }

    static void set_nav(Controls::Button const& item, bool on)
    {
        style_button(item, on ? royal_blue : transparent, transparent, on ? white : text_dim, transparent);
    }

    /// The status line: the last thing that happened on the left, running jobs on the right.
    UIElement build_status_bar()
    {
        Controls::Border bar;
        bar.Background(brush(surface));
        bar.BorderBrush(brush(outline));
        bar.BorderThickness(Thickness{ 0, 1, 0, 0 });
        bar.Padding(Thickness{ 10, 10, 10, 10 });
        auto grid = columns({ star(), autosize() });
        status_bar_ = muted(L"");
        status_bar_.TextWrapping(TextWrapping::NoWrap);
        status_bar_.TextTrimming(TextTrimming::CharacterEllipsis);
        grid.Children().Append(status_bar_);
        status_jobs_ = text(L"", body, royal_purple_bright);
        Controls::Grid::SetColumn(status_jobs_, 1);
        grid.Children().Append(status_jobs_);
        bar.Child(grid);
        Controls::Grid::SetRow(bar, 2);
        return bar;
    }

    /// A page: its heading and fixed controls, then the part that scrolls, as each egui page is.
    struct PageParts
    {
        Controls::Grid page{ nullptr };
        Flow head;
        Flow body;
    };

    /// App::page_header on Windows: the title, a line saying what the page is for, and a rule.
    PageParts make_page(hstring const& title, hstring const& subtitle)
    {
        PageParts parts;
        parts.page = rows({ autosize(), star() });
        parts.head.space(2);
        parts.head.add(text(title, 24, text_color));
        parts.head.add(muted(subtitle));
        parts.head.rule();
        parts.page.Children().Append(parts.head.panel);
        Controls::ScrollViewer scroll;
        scroll.Content(parts.body.panel);
        scroll.VerticalScrollBarVisibility(Controls::ScrollBarVisibility::Auto);
        Controls::Grid::SetRow(scroll, 1);
        parts.page.Children().Append(scroll);
        return parts;
    }

    /// A figure over its caption, for the row of counts under a page heading.
    Controls::StackPanel stat(Controls::TextBlock& value, hstring const& caption)
    {
        auto figure = column(6);
        value = text(L"0", 17, text_color);
        figure.Children().Append(value);
        figure.Children().Append(label(caption));
        return figure;
    }

    UIElement build_library()
    {
        auto parts = make_page(L"My builds", L"Everything installed on this Xbox. Play, or remove a build you no longer want.");
        auto stats = row(34);
        stats.Children().Append(stat(stat_builds_, L"BUILDS"));
        stats.Children().Append(stat(stat_downloading_, L"DOWNLOADING"));
        stats.Children().Append(stat(stat_running_, L"RUNNING"));
        stats.Children().Append(stat(stat_game_, L"GAME"));
        parts.head.add(stats);
        parts.head.space(8);
        // Play on a friend's PC: a friend hosting from Retrora on Windows (Play with friends) gives you a code, and the next
        // match is on their server, with them and their friends, through Retrora's relay.
        parts.head.add(label(L"PLAY ON A FRIEND'S PC"));
        auto friend_row = row(8);
        friend_box_ = Controls::TextBox();
        style_field(friend_box_);
        friend_box_.PlaceholderText(L"Friend's code");
        friend_box_.MaxLength(6);
        friend_box_.MinWidth(140);
        friend_box_.IsSpellCheckEnabled(false);
        friend_row.Children().Append(friend_box_);
        auto join = secondary(L"Join");
        join.Click([this](auto&&, auto&&) { set_friend_code(friend_box_.Text()); });
        friend_row.Children().Append(join);
        auto leave = secondary(L"Play on Retrora's servers");
        leave.Click([this](auto&&, auto&&) { set_friend_code(hstring{}); });
        friend_row.Children().Append(leave);
        parts.head.add(friend_row);
        friend_state_ = muted(L"Matches are on Retrora's servers.");
        parts.head.add(friend_state_);
        parts.head.space(6);
        parts.head.rule();
        library_rows_ = parts.body.panel;
        page_focus_.push_back(nullptr);
        return parts.page;
    }

    UIElement build_browse()
    {
        auto parts = make_page(L"Browse", L"Archived client builds, ready to download and install.");

        // The game is chosen here as well as in the sidebar.
        auto games = row(8);
        for (int i = 0; i < GameCount; ++i)
        {
            auto choice = segment(game_names[i], i == game_tab_);
            choice.Click([this, i](auto&&, auto&&) { choose_game(i); });
            games.Children().Append(choice);
            browse_games_.push_back(choice);
        }
        auto reload = secondary(L"Reload");
        reload.Margin(Thickness{ 10, 0, 0, 0 });
        reload.Click([this](auto&&, auto&&) {
            render_browse();
            say(L"Catalogue loaded: " + count_noun(static_cast<uint32_t>(builds_.size()), L"build"));
        });
        games.Children().Append(reload);
        parts.head.add(games);
        parts.head.space(6);

        auto search_row = row(8);
        search_row.Children().Append(centred(label(L"SEARCH")));
        search_ = Controls::TextBox();
        style_field(search_);
        search_.Width(260);
        search_.MinHeight(20);
        search_.Padding(Thickness{ 4, 1, 4, 1 });
        search_.PlaceholderText(L"Search builds");
        search_.IsSpellCheckEnabled(false);
        search_.IsTextPredictionEnabled(false);
        search_.VerticalAlignment(VerticalAlignment::Center);
        search_.TextChanged([this](auto&&, auto&&) { render_browse(); });
        search_row.Children().Append(search_);
        search_clear_ = small_button(L"Clear");
        search_clear_.Visibility(Visibility::Collapsed);
        search_clear_.Click([this](auto&&, auto&&) { search_.Text(L""); });
        search_row.Children().Append(search_clear_);
        season_label_ = centred(label(L"SEASON"));
        season_label_.Margin(Thickness{ 14, 0, 0, 0 });
        search_row.Children().Append(season_label_);
        season_ = Controls::ComboBox();
        style_field(season_);
        season_.BorderThickness(Thickness{ 0, 0, 0, 0 });
        season_.Width(250);
        season_.MinHeight(26);
        season_.SelectionChanged([this](auto&&, auto&&) {
            if (filling_seasons_) return;
            season_choice_ = std::max(0, season_.SelectedIndex());
            render_browse();
        });
        season_frame_ = Controls::Border();
        season_frame_.Background(brush(surface_high));
        season_frame_.BorderBrush(brush(outline));
        season_frame_.BorderThickness(Thickness{ 1, 1, 1, 1 });
        season_frame_.CornerRadius(CornerRadius{ 6, 6, 6, 6 });
        season_frame_.Padding(Thickness{ 6, 1, 6, 1 });
        season_frame_.Child(season_);
        search_row.Children().Append(season_frame_);
        parts.head.add(search_row);
        parts.head.space(6);

        browse_rows_ = parts.body.panel;
        page_focus_.push_back(browse_games_[0]);
        return parts.page;
    }

    UIElement build_account()
    {
        auto parts = make_page(L"Account", L"Your sign-in, and where Retrora looks for its services.");
        auto& page = parts.body;
        page.space(4);
        page.add(heading(L"Sign in"));
        page.add(words(L"This is the account the online services check. The name here is also the name the game shows over your character in the lobby."));
        page.space(6);

        // The field labels are above their inputs rather than implied by a hint, because a hint
        // disappears the moment you type in it and leaves the field unlabelled.
        page.add(label(L"USERNAME"));
        username_ = Controls::TextBox();
        style_field(username_);
        username_.MinHeight(20);
        username_.Padding(Thickness{ 4, 1, 4, 1 });
        username_.PlaceholderText(L"Your Retrora username");
        username_.MaxLength(64);
        username_.IsSpellCheckEnabled(false);
        username_.IsTextPredictionEnabled(false);
        username_.TextChanged([this](auto&&, auto&&) { update_account_buttons(); });
        page.add(username_);
        page.space(6);
        page.add(label(L"PASSWORD"));
        password_ = Controls::PasswordBox();
        style_field(password_);
        password_.MinHeight(20);
        password_.Padding(Thickness{ 4, 1, 4, 1 });
        password_.PlaceholderText(L"At least 8 characters");
        // egui's password field has no reveal button, so neither does this one, and it is the
        // same height as the username field.
        password_.PasswordRevealMode(Controls::PasswordRevealMode::Hidden);
        password_.Height(username_height);
        password_.PasswordChanged([this](auto&&, auto&&) { update_account_buttons(); });
        page.add(password_);
        page.space(10);

        auto actions = row(8);
        signin_button_ = primary(L"Sign in");
        signin_button_.Click([this](auto&&, auto&&) { submit_signin(username_.Text(), password_.Password(), false); });
        register_button_ = secondary(L"Create account");
        register_button_.Click([this](auto&&, auto&&) { submit_signin(username_.Text(), password_.Password(), true); });
        actions.Children().Append(signin_button_);
        actions.Children().Append(register_button_);
        page.add(actions);
        page.space(8);
        account_state_ = row(8);
        page.add(account_state_);
        update_account_buttons();
        page_focus_.push_back(username_);
        return parts.page;
    }

    void update_account_buttons()
    {
        if (!signin_button_) return;
        bool can_submit = !trimmed(username_.Text()).empty() && !password_.Password().empty() && !busy_;
        signin_button_.IsEnabled(can_submit);
        register_button_.IsEnabled(can_submit);
    }

    /// The row a slider sits in: what it sets, the slider, and its value in a box beside it.
    Controls::StackPanel slider_row(hstring const& caption, Controls::Slider const& slider, Controls::TextBlock& value)
    {
        auto line = row(8);
        line.Children().Append(centred(words(caption)));
        line.Children().Append(slider);
        value = words(L"");
        Controls::Border box;
        box.Background(brush(surface_high));
        box.BorderBrush(brush(outline));
        box.BorderThickness(Thickness{ 1, 1, 1, 1 });
        box.CornerRadius(CornerRadius{ 2, 2, 2, 2 });
        box.Padding(Thickness{ 6, 1, 6, 2 });
        box.VerticalAlignment(VerticalAlignment::Center);
        box.Child(value);
        line.Children().Append(box);
        return line;
    }

    /// Windows' settings_page: Launcher, Fortnite and Roblox, the same sections, words and buttons in the same order.
    UIElement build_settings()
    {
        auto parts = make_page(L"Settings", L"Launcher behaviour, and how each game's shop, cosmetics and currency work on Retrora.");
        auto values = Storage::ApplicationData::Current().LocalSettings().Values();
        auto saved = [&](wchar_t const* key, double fallback) {
            auto value = values.TryLookup(key);
            return value ? unbox_value_or<double>(value, fallback) : fallback;
        };
        if (auto v = values.TryLookup(L"after_play")) after_play_ = unbox_value_or<hstring>(v, L"stay");
        bots_on_ = saved(L"bots_on", 1.0) != 0.0;

        auto tabs = row(8);
        for (auto [caption, index] : { std::pair{ L"Launcher", 0 }, std::pair{ L"Fortnite", 1 }, std::pair{ L"Roblox", 2 } })
        {
            auto tab = segment(caption, index == settings_tab_);
            tab.Click([this, index = index](auto&&, auto&&) { show_settings_tab(index); });
            tabs.Children().Append(tab);
            settings_tabs_.push_back(tab);
        }
        parts.head.add(tabs);
        parts.head.space(6);

        // Launcher (settings_launcher).
        Flow launcher;
        launcher.space(4);
        launcher.add(heading(L"After you press Play"));
        after_play_text_ = words(L"");
        launcher.add(after_play_text_);
        launcher.space(6);
        auto after = row(8);
        for (auto [key, caption] : { std::pair{ L"tray", L"Hide in the tray" }, std::pair{ L"minimize", L"Minimize" }, std::pair{ L"close", L"Close" }, std::pair{ L"stay", L"Stay open" } })
        {
            auto b = segment(caption, after_play_ == key);
            b.Click([this, key = hstring(key)](auto&&, auto&&) { after_play_ = key; save_settings(); show_launcher_values(); });
            after.Children().Append(b);
            after_play_buttons_.push_back(b);
        }
        launcher.add(after);
        launcher.space(18);
        launcher.add(heading(L"Play with friends"));
        launcher.add(muted(L"Your local server, played by friends anywhere through Retrora's relay, like Radmin VPN: no ports to open and nothing else to install. Bots follow the host's settings."));
        friends_body_ = Controls::StackPanel();
        friends_body_.Spacing(6);
        launcher.add(friends_body_);

        // Fortnite (settings_fortnite).
        Flow fortnite;
        account_settings_top(fortnite);
        fortnite.space(18);
        fortnite.add(heading(L"Bots in matches"));
        fortnite.add(words(L"Fill Battle Royale matches with bots that drop from the bus, roam the island and fight. Takes effect at the next match."));
        fortnite.add(words(L"These apply to your local server only. Online servers always fill every match to 100 with bots of mixed difficulty."));
        auto sync = row(8);
        auto load_site = plain(L"Load website settings");
        load_site.Click([this](auto&&, auto&&) { sync_bots(false); });
        auto send_site = plain(L"Sync local settings to website");
        send_site.Click([this](auto&&, auto&&) { sync_bots(true); });
        sync.Children().Append(load_site);
        sync.Children().Append(send_site);
        bot_sync_buttons_ = { load_site, send_site };
        fortnite.add(sync);
        fortnite.space(6);
        auto on_off = row(8);
        for (auto [caption, on] : { std::pair{ L"Off", false }, std::pair{ L"On", true } })
        {
            auto b = segment(caption, bots_on_ == on);
            b.Click([this, on = on](auto&&, auto&&) {
                if (bots_on_ == on) return;
                bots_on_ = on;
                save_settings();
                show_launcher_values();
                if (signed_in()) { bots_upload_.Stop(); bots_upload_.Start(); }
            });
            on_off.Children().Append(b);
            bots_switch_.push_back(b);
        }
        fortnite.add(on_off);
        fortnite.space(6);
        bots_ = Controls::Slider();
        style_slider(bots_);
        bots_.Minimum(1);
        bots_.Maximum(99);
        bots_.StepFrequency(1);
        bots_.Value(saved(L"bots", 49));
        bots_count_row_ = slider_row(L"How many", bots_, bots_value_);
        fortnite.add(bots_count_row_);
        fortnite.space(6);
        difficulty_ = Controls::Slider();
        style_slider(difficulty_);
        difficulty_.Minimum(0);
        difficulty_.Maximum(4);
        difficulty_.StepFrequency(1);
        difficulty_.Value(saved(L"bot_difficulty", 1));
        fortnite.add(slider_row(L"Difficulty", difficulty_, difficulty_value_));
        account_settings(fortnite);

        // The controller's look sensitivity, invert and view distance are not on Windows' settings page, so they are not
        // shown here either; they keep their saved values and still go to the game.
        sensitivity_ = Controls::Slider();
        style_slider(sensitivity_);
        sensitivity_.Minimum(0.3);
        sensitivity_.Maximum(3.0);
        sensitivity_.StepFrequency(0.1);
        sensitivity_.Value(saved(L"sensitivity", 1.0));
        slider_row(L"Look sensitivity", sensitivity_, sensitivity_value_);
        invert_y_ = saved(L"invert_y", 0.0) != 0.0;
        invert_off_ = segment(L"Off", !invert_y_);
        invert_on_ = segment(L"On", invert_y_);
        view_distance_ = Controls::Slider();
        style_slider(view_distance_);
        view_distance_.Minimum(150);
        view_distance_.Maximum(1500);
        view_distance_.StepFrequency(50);
        view_distance_.Value(saved(L"view_distance", 600));
        slider_row(L"View distance", view_distance_, view_value_);

        // Roblox (settings_roblox).
        Flow roblox;
        roblox.add(heading(L"Roblox"));
        roblox.add(words(L"Roblox clients start with the old Visual C++ runtime they need (Retrora fetches it once if your PC lacks it) and talk to Retrora's own services. None of Fortnite's settings apply to Roblox."));
        roblox.space(8);
        roblox.add(muted(L"Roblox has no settings of its own yet. Install a Roblox client from Browse and press Play."));

        bots_upload_ = DispatcherTimer();
        bots_upload_.Interval(std::chrono::milliseconds(1200));
        bots_upload_.Tick([this](auto&&, auto&&) {
            bots_upload_.Stop();
            sync_bots(true);
        });
        for (auto slider : { sensitivity_, view_distance_, bots_, difficulty_ })
        {
            slider.ValueChanged([this, slider](auto&&, auto&&) {
                save_settings();
                show_setting_values();
                if (!applying_ && (slider == bots_ || slider == difficulty_) && signed_in())
                {
                    // Uploaded once the slider rests, as Windows does when a drag stops.
                    bots_upload_.Stop();
                    bots_upload_.Start();
                }
            });
        }
        show_setting_values();
        show_launcher_values();

        auto panels = Controls::Grid();
        settings_panels_ = { launcher.panel, fortnite.panel, roblox.panel };
        for (auto& panel : settings_panels_) panels.Children().Append(panel);
        parts.body.add(panels);
        show_settings_tab(settings_tab_);
        page_focus_.push_back(settings_tabs_[0]);
        return parts.page;
    }

    /// The Launcher tab's lines that follow its choices, and the bots' Off/On, as Windows redraws them each frame.
    void show_launcher_values()
    {
        if (!after_play_text_) return;
        static constexpr std::pair<wchar_t const*, wchar_t const*> described[] = {
            { L"tray", L"Retrora steps aside while you play; it comes back when you leave the game." },
            { L"minimize", L"Retrora goes to the background while you play." },
            { L"close", L"Retrora gives the screen to the game and comes back only when you open it again." },
            { L"stay", L"Retrora stays where it is; the game opens over it, and B brings Retrora back." },
        };
        for (size_t i = 0; i < 4; ++i)
        {
            bool on = after_play_ == described[i].first;
            set_segment(after_play_buttons_[i], on);
            if (on) after_play_text_.Text(hstring(L"When you press Play: ") + described[i].second);
        }
        friends_body_.Children().Clear();
        friends_body_.Children().Append(words(L"Hosting a server and joining one by code are in Retrora for Windows. On Xbox, Play puts you in the same online match as Windows, web and iPhone players, so friends meet there."));
        set_segment(bots_switch_[0], !bots_on_);
        set_segment(bots_switch_[1], bots_on_);
        if (bots_count_row_) bots_count_row_.Visibility(bots_on_ ? Visibility::Visible : Visibility::Collapsed);
    }

    void show_settings_tab(int index)
    {
        settings_tab_ = index;
        for (int i = 0; i < static_cast<int>(settings_tabs_.size()); ++i)
        {
            set_segment(settings_tabs_[i], i == index);
            settings_panels_[i].Visibility(i == index ? Visibility::Visible : Visibility::Collapsed);
        }
        // As on Windows: the account's bot settings are fetched when the tab opens for a new account.
        if (index == 1 && signed_in() && bots_account_ != user_) sync_bots(false);
        if (index == 1 && signed_in()) load_gameplay();
    }

    void show_setting_values()
    {
        if (!bots_value_) return;
        wchar_t buffer[32]{};
        bots_value_.Text(to_hstring(static_cast<int>(bots_.Value())));
        difficulty_value_.Text(difficulties[std::clamp(static_cast<int>(difficulty_.Value()), 0, 4)].label);
        swprintf_s(buffer, L"%.1f", sensitivity_.Value());
        sensitivity_value_.Text(buffer);
        view_value_.Text(to_hstring(static_cast<int>(view_distance_.Value())) + L" m");
    }

    void set_invert(bool on)
    {
        invert_y_ = on;
        set_segment(invert_off_, !on);
        set_segment(invert_on_, on);
        save_settings();
    }

    // ------------------------------------------------------------------ Settings > Fortnite, kept with the account

    struct Choice { hstring caption; Json::IJsonValue value; };
    static Json::IJsonValue jstr(wchar_t const* s) { return Json::JsonValue::CreateStringValue(s); }
    static Json::IJsonValue jbool(bool b) { return Json::JsonValue::CreateBooleanValue(b); }
    static Json::IJsonValue jnum(double n) { return Json::JsonValue::CreateNumberValue(n); }

    hstring gstr(wchar_t const* key) const { return gameplay_ && gameplay_.HasKey(key) ? gameplay_.GetNamedString(key, L"") : hstring{}; }
    double gnum(wchar_t const* key, double fallback) const { return gameplay_ && gameplay_.HasKey(key) ? gameplay_.GetNamedNumber(key, fallback) : fallback; }
    bool gbool(wchar_t const* key) const { return gameplay_ && gameplay_.HasKey(key) && gameplay_.GetNamedBoolean(key, false); }

    /// A row of segments for one setting: the chosen one is lit, a press saves it to the account.
    Controls::StackPanel choice_row(hstring key, std::vector<Choice> choices)
    {
        auto r = row(8);
        std::vector<Controls::Button> buttons;
        for (auto& c : choices)
        {
            auto b = segment(c.caption, false);
            b.Click([this, key, value = c.value](auto&&, auto&&) { set_gameplay(key, value); });
            r.Children().Append(b);
            buttons.push_back(b);
        }
        gameplay_views_.push_back([this, key, choices, buttons]() {
            auto now = gameplay_ && gameplay_.HasKey(key) ? gameplay_.GetNamedValue(key).Stringify() : hstring{};
            for (size_t i = 0; i < buttons.size(); ++i) set_segment(buttons[i], !now.empty() && now == choices[i].value.Stringify());
        });
        return r;
    }

    /// Shown only while `when` holds.
    void shown_when(UIElement const& element, std::function<bool()> when)
    {
        gameplay_views_.push_back([element, when]() { element.Visibility(when() ? Visibility::Visible : Visibility::Collapsed); });
    }

    /// gameplay.rs's label for the stored choice.
    hstring label_of(wchar_t const* key) const
    {
        static constexpr std::pair<wchar_t const*, wchar_t const*> labels[] = {
            { L"quests", L"Normal (500)" }, { L"quests_easy", L"Easy (250)" }, { L"quests_hard", L"Hard (1,000)" }, { L"quests_brutal", L"Brutal (2,500)" },
            { L"infinite", L"\u221e Infinite" }, { L"shop", L"V-Bucks shop (free)" }, { L"matches", L"Earned in matches" }, { L"custom", L"Custom amount" },
            { L"rotating", L"This season's items, rotating" }, { L"rotating_all", L"Every season, rotating" }, { L"all", L"This season's items, always" },
            { L"all_seasons", L"Every season's items, always" }, { L"season", L"This season's only" },
        };
        auto value = gstr(key);
        if (std::wstring_view(key) == L"cosmetics" && value == L"all") return L"Everything, all seasons";
        for (auto& [k, v] : labels) if (value == k) return v;
        return value;
    }

    /// player_settings.rs's defaults, until the account's arrive.
    static Json::JsonObject gameplay_defaults()
    {
        Json::JsonObject d{ nullptr };
        Json::JsonObject::TryParse(LR"({"cosmetics":"season","item_shop":"rotating","battle_pass":"levels","pass_start_level":1,"vbucks":"shop","custom_vbucks":10000,"founder_pack":false,"all_banners":false,"bots":true,"bot_count":24,"bot_difficulty":"normal","winterfest":false,"winterfest_unlock":"daily","winterfest_per_day":1,"winterfest_start":""})", d);
        return d;
    }

    void set_gameplay(hstring const& key, Json::IJsonValue const& value)
    {
        if (!gameplay_) gameplay_ = gameplay_defaults();
        gameplay_.SetNamedValue(key, value);
        if (key == L"winterfest" && value.GetBoolean() && gstr(L"winterfest_start").empty()) gameplay_.SetNamedValue(L"winterfest_start", jstr(today().c_str()));
        refresh_gameplay();
        if (signed_in()) save_gameplay();
        else
        {
            gameplay_pending_ = true;
            say(L"Settings saved.");
        }
    }

    void refresh_gameplay()
    {
        for (auto& view : gameplay_views_) view();
    }

    static std::wstring today()
    {
        auto now = std::time(nullptr);
        std::tm local{};
        localtime_s(&local, &now);
        wchar_t buffer[16]{};
        wcsftime(buffer, 16, L"%Y-%m-%d", &local);
        return buffer;
    }

    static long long day_number(hstring const& date)
    {
        int y = 0, m = 0, d = 0;
        if (swscanf_s(date.c_str(), L"%d-%d-%d", &y, &m, &d) != 3) return LLONG_MIN;
        std::tm t{};
        t.tm_year = y - 1900; t.tm_mon = m - 1; t.tm_mday = d; t.tm_hour = 12;
        return static_cast<long long>(_mkgmtime(&t) / 86400);
    }

    fire_and_forget load_gameplay()
    {
        auto self = get_strong();
        auto answer = co_await authed(L"GET", L"/api/v1/me/gameplay", nullptr);
        if (status_of(answer) != 200) co_return;
        answer.Remove(L"_status");
        gameplay_ = answer;
        refresh_gameplay();
    }

    fire_and_forget save_gameplay()
    {
        auto self = get_strong();
        Json::JsonObject body;
        Json::JsonObject::TryParse(gameplay_.Stringify(), body);
        auto answer = co_await authed(L"PUT", L"/api/v1/me/gameplay", body);
        if (status_of(answer) != 200)
        {
            say(problem_of(answer));
            load_gameplay();
            co_return;
        }
        answer.Remove(L"_status");
        gameplay_ = answer;
        gameplay_pending_ = false;
        refresh_gameplay();
        say(L"Settings saved.");
    }

    /// Settings > Fortnite's first three sections on Windows.
    void account_settings_top(Flow& f)
    {
        if (!gameplay_) gameplay_ = gameplay_defaults();
        f.space(4);
        f.add(heading(L"Cosmetics"));
        f.add(words(L"The original way: only what this season offers (its free items and what the shop sells). Or unlock every outfit, glider, harvesting tool and emote Retrora knows of, from all seasons. Switching back takes the extras away again; anything you bought stays. There are no chat commands for this: this setting is the only switch."));
        f.space(6);
        f.add(choice_row(L"cosmetics", { { L"This season's only", jstr(L"season") }, { L"Everything, all seasons", jstr(L"all") } }));

        f.space(18);
        f.add(heading(L"Founder's Pack"));
        f.add(words(L"The original game gave the Founder's glider, umbrella and banners only to founders. Off is the original; On gives them to you, for every season that has them. In a game you can also type /founder in chat (/founder off to switch it off)."));
        f.space(6);
        f.add(choice_row(L"founder_pack", { { L"Off (original)", jbool(false) }, { L"On", jbool(true) } }));

        f.space(18);
        f.add(heading(L"Banners"));
        f.add(words(L"Later seasons added many more banner icons. Standard keeps the original set; All unlocks every banner icon Retrora knows of, so you can pick any in the banner editor."));
        f.space(6);
        f.add(choice_row(L"all_banners", { { L"Standard", jbool(false) }, { L"All banners", jbool(true) } }));
    }

    /// Settings > Fortnite after the bots on Windows.
    void account_settings(Flow& f)
    {
        f.space(18);
        f.add(heading(L"Item shop"));
        f.add(words(L"Whether the shop has a few items that change every day, or already has every item in it."));
        f.space(6);
        f.add(choice_row(L"item_shop", { { L"This season's items, rotating", jstr(L"rotating") }, { L"Every season, rotating", jstr(L"rotating_all") } }));
        f.add(choice_row(L"item_shop", { { L"This season's items, always", jstr(L"all") }, { L"Every season's items, always", jstr(L"all_seasons") } }));

        f.space(18);
        f.add(heading(L"Battle pass"));
        f.add(words(L"Unlock the pass's rewards by levelling up, or have the whole pass open from the start."));
        f.space(6);
        f.add(choice_row(L"battle_pass", { { L"Unlock level by level", jstr(L"levels") }, { L"Fully unlocked", jstr(L"unlocked") } }));
        auto start = row(8);
        start.Children().Append(centred(words(L"Start at level")));
        start.Children().Append(choice_row(L"pass_start_level", { { L"1", jnum(1) }, { L"10", jnum(10) }, { L"25", jnum(25) }, { L"50", jnum(50) }, { L"75", jnum(75) }, { L"100", jnum(100) } }));
        auto start_note = muted(L"Raises a pass that is below this level; it never takes progress away.");
        auto start_box = Controls::StackPanel();
        start_box.Spacing(4);
        start_box.Children().Append(start);
        start_box.Children().Append(start_note);
        f.add(start_box);
        shown_when(start_box, [this]() { return gstr(L"battle_pass") == L"levels"; });

        f.space(18);
        f.add(heading(L"V-Bucks"));
        f.add(words(L"Earn them from quests (a daily reward), never run out, or take them from the V-Bucks shop, where every pack is free."));
        f.space(6);
        f.add(choice_row(L"vbucks", { { L"Quests", jstr(L"quests") }, { L"\u221e Infinite", jstr(L"infinite") }, { L"V-Bucks shop (free)", jstr(L"shop") }, { L"Earned in matches", jstr(L"matches") }, { L"Custom amount", jstr(L"custom") } }));
        auto quests = Controls::StackPanel();
        quests.Spacing(4);
        quests.Children().Append(muted(L"The daily quest pays more the harder it is."));
        quests.Children().Append(choice_row(L"vbucks", { { L"Easy (250)", jstr(L"quests_easy") }, { L"Normal (500)", jstr(L"quests") }, { L"Hard (1,000)", jstr(L"quests_hard") }, { L"Brutal (2,500)", jstr(L"quests_brutal") } }));
        f.add(quests);
        shown_when(quests, [this]() { return std::wstring_view(gstr(L"vbucks")).substr(0, 6) == L"quests"; });
        auto custom = row(8);
        custom.Children().Append(centred(words(L"Amount")));
        auto amount = Controls::TextBox();
        style_field(amount);
        amount.Width(140);
        amount.LostFocus([this, amount](auto&&, auto&&) {
            std::wstring digits;
            for (auto c : std::wstring_view(amount.Text())) if (iswdigit(c)) digits += c;
            if (!digits.empty() && gameplay_) set_gameplay(L"custom_vbucks", jnum(std::min(999999999.0, std::stod(digits))));
        });
        custom.Children().Append(amount);
        custom.Children().Append(centred(muted(L"Set when you pick it or change it; spending lowers it from there.")));
        f.add(custom);
        shown_when(custom, [this, amount]() {
            amount.Text(to_hstring(static_cast<long long>(gnum(L"custom_vbucks", 10000))));
            return gstr(L"vbucks") == L"custom";
        });
        auto shop_note = muted(L"Press Purchase on a pack in the game's Store tab. Retrora shows a confirmation and adds the V-Bucks to your account.");
        f.add(shop_note);
        shown_when(shop_note, [this]() { return gstr(L"vbucks") == L"shop"; });

        f.space(18);
        f.add(heading(L"Winterfest"));
        f.add(words(L"Fourteen winter gifts. Pick how they reach you: everything on the first day, or a set number each day from the start date. A gift that is not open yet is not in your Locker; the game shows them the next time you sign in."));
        f.space(6);
        f.add(choice_row(L"winterfest", { { L"Off", jbool(false) }, { L"On", jbool(true) } }));
        auto winter = Controls::StackPanel();
        winter.Spacing(6);
        auto unlock = row(8);
        std::vector<std::pair<hstring, int>> modes = { { L"All 14 at once", 0 }, { L"One a day", 1 }, { L"2 a day", 2 }, { L"3 a day", 3 }, { L"7 a day", 7 } };
        std::vector<Controls::Button> unlock_buttons;
        for (auto& [caption, per_day] : modes)
        {
            auto b = segment(caption, false);
            b.Click([this, per_day = per_day](auto&&, auto&&) {
                if (!gameplay_) return;
                gameplay_.SetNamedValue(L"winterfest_unlock", jstr(per_day == 0 ? L"all" : L"daily"));
                if (per_day > 0) gameplay_.SetNamedValue(L"winterfest_per_day", jnum(per_day));
                refresh_gameplay();
                save_gameplay();
            });
            unlock.Children().Append(b);
            unlock_buttons.push_back(b);
        }
        gameplay_views_.push_back([this, modes, unlock_buttons]() {
            int now = gstr(L"winterfest_unlock") == L"all" ? 0 : static_cast<int>(gnum(L"winterfest_per_day", 1));
            for (size_t i = 0; i < modes.size(); ++i) set_segment(unlock_buttons[i], modes[i].second == now);
        });
        winter.Children().Append(unlock);
        auto starts = row(8);
        starts.Children().Append(centred(words(L"Starts")));
        auto date = Controls::TextBox();
        style_field(date);
        date.Width(130);
        date.PlaceholderText(L"YYYY-MM-DD");
        date.LostFocus([this, date](auto&&, auto&&) { if (gameplay_ && date.Text() != gstr(L"winterfest_start")) set_gameplay(L"winterfest_start", Json::JsonValue::CreateStringValue(date.Text())); });
        starts.Children().Append(date);
        auto start_today = plain(L"Start today");
        start_today.Click([this](auto&&, auto&&) { set_gameplay(L"winterfest_start", jstr(today().c_str())); });
        starts.Children().Append(start_today);
        winter.Children().Append(starts);
        auto opened = muted(L"");
        winter.Children().Append(opened);
        f.add(winter);
        gameplay_views_.push_back([this, date, opened]() {
            date.Text(gstr(L"winterfest_start"));
            auto start_day = day_number(gstr(L"winterfest_start"));
            auto now = day_number(hstring(today()));
            if (start_day == LLONG_MIN) opened.Text(L"Type the start date as YYYY-MM-DD.");
            else if (now < start_day) opened.Text(L"Not started yet: no gifts are open.");
            else if (gstr(L"winterfest_unlock") == L"all") opened.Text(L"All 14 gifts are open.");
            else opened.Text(to_hstring(std::min<long long>((now - start_day + 1) * static_cast<long long>(gnum(L"winterfest_per_day", 1)), 14)) + L" of 14 gifts open today.");
        });
        shown_when(winter, [this]() { return gbool(L"winterfest"); });

        f.space(14);
        f.add(muted(L"Levelling the pass is by playing matches, which need a game server Retrora does not have yet, so until then that choice starts at level 1."));
        refresh_gameplay();
    }

    // ------------------------------------------------------------------ the first-run setup (setup.rs)

    UIElement build_setup()
    {
        setup_ = Controls::Grid();
        setup_.Background(brush(backdrop));
        setup_.Padding(Thickness{ 24, 24, 24, 24 });
        setup_.Visibility(Visibility::Collapsed);

        Controls::ScrollViewer scroll;
        Flow page;
        auto top = column(0);
        top.HorizontalAlignment(HorizontalAlignment::Center);
        Controls::Border gap_above;
        gap_above.Height(10);
        top.Children().Append(gap_above);
        Controls::Image logo;
        logo.Source(Media::Imaging::BitmapImage(Uri(L"ms-appx:///Assets/Logo.png")));
        logo.Width(56);
        logo.Height(56);
        logo.HorizontalAlignment(HorizontalAlignment::Center);
        top.Children().Append(logo);
        auto wordmark = text(L"RETRORA", 30, royal_purple_bright);
        wordmark.HorizontalAlignment(HorizontalAlignment::Center);
        wordmark.Margin(Thickness{ 0, 12, 0, 0 });
        top.Children().Append(wordmark);
        page.add(top);
        page.space(10);

        Flow middle;
        middle.panel.MaxWidth(640);
        middle.panel.HorizontalAlignment(HorizontalAlignment::Stretch);
        setup_progress_ = row(8);
        middle.add(setup_progress_);
        middle.space(12);
        Flow inside;
        setup_title_ = text(L"", 24, text_color);
        inside.add(setup_title_);
        inside.space(6);
        setup_body_ = column(0);
        inside.add(setup_body_);
        middle.add(card(inside.panel));
        middle.space(12);

        auto buttons = columns({ autosize(), star(), autosize() });
        setup_back_ = secondary(L"Back");
        setup_back_.Click([this](auto&&, auto&&) { show_setup(setup_step_ - 1); });
        buttons.Children().Append(setup_back_);
        auto right = row(8);
        setup_skip_ = secondary(L"Skip setup");
        setup_skip_.Click([this](auto&&, auto&&) { finish_setup(); });
        setup_next_ = primary(L"Next");
        setup_next_.Click([this](auto&&, auto&&) {
            if (setup_step_ + 1 < SetupSteps) show_setup(setup_step_ + 1);
            else finish_setup();
        });
        right.Children().Append(setup_skip_);
        right.Children().Append(setup_next_);
        Controls::Grid::SetColumn(right, 2);
        buttons.Children().Append(right);
        middle.add(buttons);
        setup_status_ = muted(L"");
        middle.add(setup_status_);

        auto centre = columns({ star(), autosize(), star() });
        middle.panel.Width(640);
        Controls::Grid::SetColumn(middle.panel, 1);
        centre.Children().Append(middle.panel);
        page.add(centre);
        scroll.Content(page.panel);
        setup_.Children().Append(scroll);

        setup_user_ = Controls::TextBox();
        style_field(setup_user_);
        setup_user_.MinHeight(20);
        setup_user_.Padding(Thickness{ 4, 1, 4, 1 });
        setup_user_.PlaceholderText(L"Username or name@retrora.org");
        setup_user_.MaxLength(64);
        setup_user_.IsSpellCheckEnabled(false);
        setup_user_.IsTextPredictionEnabled(false);
        setup_user_.TextChanged([this](auto&&, auto&&) { if (setup_step_ == 1) render_setup(false); });
        setup_pass_ = Controls::PasswordBox();
        style_field(setup_pass_);
        setup_pass_.MinHeight(20);
        setup_pass_.Padding(Thickness{ 4, 1, 4, 1 });
        setup_pass_.PlaceholderText(L"At least 8 characters");
        // egui's password field has no reveal button, so neither does this one, and it is the
        // same height as the username field.
        setup_pass_.PasswordRevealMode(Controls::PasswordRevealMode::Hidden);
        setup_pass_.Height(username_height);
        setup_pass_.PasswordChanged([this](auto&&, auto&&) { if (setup_step_ == 1) render_setup(false); });
        return setup_;
    }

    bool setup_done() const
    {
        auto value = Storage::ApplicationData::Current().LocalSettings().Values().TryLookup(L"setup-done");
        return value && unbox_value_or<bool>(value, false);
    }

    /// setup::needed: never once finished or skipped, and not for an install that already has
    /// both an account and a build.
    bool setup_needed() const
    {
        // No first-run setup on a console (the owner, 2026-11-01: platforms where you cannot choose where builds go "should not have a
        // setup ... it auto chooses best"). The Xbox keeps its builds in the app's own storage and has nothing to choose, so the app
        // opens straight on My builds; the Discord stays one press away in the sidebar.
        return false;
    }

    void show_setup(int step)
    {
        if (step < 0 || step >= SetupSteps) return;
        setup_step_ = step;
        shell_.Visibility(Visibility::Collapsed);
        setup_.Visibility(Visibility::Visible);
        setup_status_.Text(L"");
        render_setup(true);
    }

    void render_setup(bool focus)
    {
        auto step = setup_step_;
        setup_progress_.Children().Clear();
        for (int i = 0; i < SetupSteps; ++i)
        {
            Color color = i < step ? ok_green : i == step ? royal_blue_bright : text_faint;
            hstring caption = (i < step ? hstring(L"✓ ") : to_hstring(i + 1) + L" ") + setup_titles[i];
            setup_progress_.Children().Append(text(caption, body, color));
            if (i + 1 < SetupSteps) setup_progress_.Children().Append(text(L"•", body, outline));
        }
        setup_title_.Text(setup_titles[step]);

        // The fields are kept between visits, so what was typed survives Back and Next.
        if (auto parent = setup_user_.Parent().try_as<Controls::Panel>())
        {
            uint32_t at = 0;
            if (parent.Children().IndexOf(setup_user_, at)) parent.Children().RemoveAt(at);
            if (parent.Children().IndexOf(setup_pass_, at)) parent.Children().RemoveAt(at);
        }
        setup_body_.Children().Clear();
        Flow page{ setup_body_ };
        switch (step)
        {
        case 0:
            page.add(words(L"Retrora runs older Fortnite and Roblox builds against its own servers, on your own Xbox."));
            page.space(8);
            page.add(muted(L"This takes about a minute:"));
            for (auto line : { L"Join the Discord for news and help." })
            {
                page.add(words(hstring(L"   \u2022  ") + line));
            }
            page.space(8);
            page.add(muted(L"Your account, builds and game options are on the Account and Settings pages."));
            break;
        case 1:
        {
            page.add(words(L"Retrora's Discord has the news first, help when something does not work, and people to play with."));
            page.space(8);
            auto open = primary(L"Open the Discord");
            open.HorizontalAlignment(HorizontalAlignment::Left);
            open.Click([](auto&&, auto&&) { Windows::System::Launcher::LaunchUriAsync(Uri(discord_link)); });
            page.add(open);
            page.space(6);
            page.add(muted(discord_link));
            break;
        }
        default:
            page.add(words(L"Everything is set. Press Play on a build in My builds."));
            page.space(8);
            page.add(muted(L"Builds: " + to_hstring(installed_count())));
            page.add(muted(L"Sign in on the Account page, and download builds from Browse."));
            break;
        }

        setup_back_.Visibility(step > 0 ? Visibility::Visible : Visibility::Collapsed);
        setup_skip_.Visibility(step + 1 < SetupSteps ? Visibility::Visible : Visibility::Collapsed);
        setup_next_.Content(box_value(step + 1 >= SetupSteps ? L"Finish" : L"Next"));
        if (focus) setup_next_.Focus(FocusState::Programmatic);
    }

    void finish_setup()
    {
        Storage::ApplicationData::Current().LocalSettings().Values().Insert(L"setup-done", box_value(true));
        setup_step_ = -1;
        setup_.Visibility(Visibility::Collapsed);
        shell_.Visibility(Visibility::Visible);
        show_page(setup_then_browse_ ? Browse : MyBuilds);
        setup_then_browse_ = false;
        say(L"Setup finished.");
    }

    // ------------------------------------------------------------------ the game screen

    UIElement build_game()
    {
        game_ = Controls::Grid();
        game_.Visibility(Visibility::Collapsed);
        game_.Background(brush(black));
        panel_ = Controls::SwapChainPanel();
        panel_.SizeChanged([this](auto&&, SizeChangedEventArgs const& args) {
            if (playing_ && engine_.resize) engine_.resize(pixel(args.NewSize().Width), pixel(args.NewSize().Height));
        });
        game_.Children().Append(panel_);

        loading_ = column(14);
        loading_.HorizontalAlignment(HorizontalAlignment::Center);
        loading_.VerticalAlignment(VerticalAlignment::Center);
        muxc::ProgressRing ring;
        ring.IsActive(true);
        ring.Width(48);
        ring.Height(48);
        loading_.Children().Append(ring);
        loading_text_ = game_text(L"Loading", 20, white, false);
        loading_text_.HorizontalAlignment(HorizontalAlignment::Center);
        loading_.Children().Append(loading_text_);
        game_.Children().Append(loading_);

        game_.Children().Append(build_lobby());

        // The match HUD.
        hud_ = Controls::Grid();
        hud_.Visibility(Visibility::Collapsed);
        hud_.Padding(Thickness{ 64, 36, 64, 40 });
        hud_.IsHitTestVisible(false);
        auto top_right = column(4);
        top_right.HorizontalAlignment(HorizontalAlignment::Right);
        hud_left_ = game_text(L"", 22, white);
        hud_storm_ = game_text(L"", 18, white, false);
        top_right.Children().Append(hud_left_);
        top_right.Children().Append(hud_storm_);
        hud_.Children().Append(top_right);
        auto bottom_left = column(6);
        bottom_left.VerticalAlignment(VerticalAlignment::Bottom);
        hud_shield_ = game_text(L"", 22, Color{ 255, 70, 160, 255 });
        hud_health_ = game_text(L"", 22, ok_green);
        bottom_left.Children().Append(hud_shield_);
        bottom_left.Children().Append(hud_health_);
        hud_.Children().Append(bottom_left);
        hud_weapon_ = game_text(L"", 22, white);
        hud_weapon_.HorizontalAlignment(HorizontalAlignment::Right);
        hud_weapon_.VerticalAlignment(VerticalAlignment::Bottom);
        hud_.Children().Append(hud_weapon_);
        hud_prompt_ = game_text(L"", 20, white, false);
        hud_prompt_.HorizontalAlignment(HorizontalAlignment::Center);
        hud_prompt_.VerticalAlignment(VerticalAlignment::Center);
        hud_prompt_.Margin(Thickness{ 0, 160, 0, 0 });
        hud_.Children().Append(hud_prompt_);
        game_.Children().Append(hud_);

        pause_ = column(8);
        pause_.Visibility(Visibility::Collapsed);
        pause_.HorizontalAlignment(HorizontalAlignment::Center);
        pause_.VerticalAlignment(VerticalAlignment::Center);
        pause_.Padding(Thickness{ 28, 22, 28, 22 });
        pause_.Background(brush(Color{ 235, 14, 14, 22 }));
        pause_.CornerRadius(CornerRadius{ 8, 8, 8, 8 });
        pause_.Children().Append(text(L"Paused", 24, text_color));
        pause_resume_ = primary(L"Resume");
        pause_resume_.Click([this](auto&&, auto&&) { set_paused(false); });
        auto pause_lobby = secondary(L"Return to lobby");
        pause_lobby.Click([this](auto&&, auto&&) { leave_match(); });
        auto pause_quit = secondary(L"Back to Retrora");
        pause_quit.Click([this](auto&&, auto&&) { stop_game(); });
        for (auto b : { pause_resume_, pause_lobby, pause_quit })
        {
            b.HorizontalAlignment(HorizontalAlignment::Stretch);
            pause_.Children().Append(b);
        }
        game_.Children().Append(pause_);

        ended_ = column(14);
        ended_.Visibility(Visibility::Collapsed);
        ended_.HorizontalAlignment(HorizontalAlignment::Center);
        ended_.VerticalAlignment(VerticalAlignment::Center);
        ended_.Padding(Thickness{ 48, 36, 48, 36 });
        ended_.Background(brush(Color{ 230, 6, 6, 10 }));
        ended_text_ = game_text(L"", 34, Color{ 255, 255, 212, 0 });
        ended_.Children().Append(ended_text_);
        ended_back_ = primary(L"Return to lobby");
        ended_back_.Click([this](auto&&, auto&&) { leave_match(); });
        ended_.Children().Append(ended_back_);
        game_.Children().Append(ended_);

        game_error_ = text(L"", 15, danger);
        game_error_.Margin(Thickness{ 40, 24, 40, 24 });
        game_error_.VerticalAlignment(VerticalAlignment::Top);
        game_.Children().Append(game_error_);
        return game_;
    }

    /// The real 1.8.1 client's lobby controls over the engine's lobby, laid out on its own
    /// 1600x900 screen (docs/reference-1.8.1/07-lobby.jpg) and scaled to the display.
    UIElement build_lobby()
    {
        lobby_ = Controls::Grid();
        lobby_.Visibility(Visibility::Collapsed);
        Controls::Viewbox view;
        view.Stretch(Media::Stretch::Uniform);
        Controls::Canvas screen;
        screen.Width(1600);
        screen.Height(900);

        // The name tag over the character: a crown, the name with its dotted underline, "Not Ready".
        auto tag = column(2);
        tag.Width(400);
        auto name_line = row(5);
        name_line.HorizontalAlignment(HorizontalAlignment::Center);
        name_line.Children().Append(game_text(L"♛", 17, Color{ 255, 255, 206, 64 }, false));
        lobby_name_ = game_text(L"Player", 19, white);
        name_line.Children().Append(lobby_name_);
        tag.Children().Append(name_line);
        Shapes::Line dots;
        dots.X1(0);
        dots.X2(124);
        dots.Stroke(brush(Color{ 255, 220, 226, 240 }));
        dots.StrokeThickness(1.5);
        Media::DoubleCollection dash;
        dash.Append(1.5);
        dash.Append(2.5);
        dots.StrokeDashArray(dash);
        dots.HorizontalAlignment(HorizontalAlignment::Center);
        tag.Children().Append(dots);
        auto ready = game_text(L"Not Ready", 19, Color{ 255, 240, 96, 96 });
        lobby_ready_ = ready;
        ready.HorizontalAlignment(HorizontalAlignment::Center);
        tag.Children().Append(ready);
        place(screen, tag, 612, 186);

        // Match Type and Squad Fill, each a label and an arrow selector, over a dark band.
        Controls::Border band;
        band.Width(353);
        band.Height(104);
        band.Background(brush(Color{ 120, 10, 16, 32 }));
        place(screen, band, 1237, 662);
        place(screen, game_text(L"Match Type", 18, Color{ 255, 205, 214, 230 }), 1245, 678);
        place(screen, selector(L"Solo", Color{ 255, 72, 122, 206 }, Color{ 255, 150, 196, 255 }, white), 1408, 670);
        place(screen, game_text(L"Squad Fill", 18, Color{ 255, 205, 214, 230 }), 1245, 726);
        place(screen, selector(L"No Fill", Color{ 255, 98, 106, 126 }, Color{ 255, 132, 140, 160 }, Color{ 255, 44, 52, 70 }), 1408, 720);

        // Play: pale blue, the word at the left, as the client draws it.
        lobby_play_ = Controls::Button();
        Media::LinearGradientBrush shine;
        shine.StartPoint(Point{ 0, 0 });
        shine.EndPoint(Point{ 0, 1 });
        Media::GradientStop top_stop;
        top_stop.Color(Color{ 255, 246, 249, 255 });
        top_stop.Offset(0);
        Media::GradientStop bottom_stop;
        bottom_stop.Color(Color{ 255, 172, 197, 238 });
        bottom_stop.Offset(1);
        shine.GradientStops().Append(top_stop);
        shine.GradientStops().Append(bottom_stop);
        // Matchmaking, over Match Type once Play is pressed (docs/reference-1.8.1/20-matchmaking.jpg).
        matchmaking_ = Controls::StackPanel();
        matchmaking_.Visibility(Visibility::Collapsed);
        Controls::Border yellow;
        yellow.Width(346);
        yellow.Height(55);
        yellow.Background(brush(Color{ 255, 255, 236, 64 }));
        yellow.Padding(Thickness{ 63, 0, 0, 2 });
        auto searching = game_text(L"Matchmaking", 22, Color{ 255, 24, 30, 48 });
        searching.FontWeight(Windows::UI::Text::FontWeights::Bold());
        searching.VerticalAlignment(VerticalAlignment::Center);
        yellow.Child(searching);
        matchmaking_.Children().Append(yellow);
        matchmaking_text_ = game_text(L"Waiting for server...", 18, Color{ 255, 205, 214, 230 });
        matchmaking_text_.Margin(Thickness{ 8, 10, 0, 0 });
        matchmaking_.Children().Append(matchmaking_text_);
        place(screen, matchmaking_, 1237, 566);

        auto play_caption = game_text(L"Play", 28, Color{ 255, 26, 36, 62 });
        lobby_play_caption_ = play_caption;
        play_caption.FontWeight(Windows::UI::Text::FontWeights::Bold());
        lobby_play_.Content(play_caption);
        lobby_play_.Width(328);
        lobby_play_.Height(52);
        lobby_play_.HorizontalContentAlignment(HorizontalAlignment::Left);
        lobby_play_.VerticalContentAlignment(VerticalAlignment::Center);
        lobby_play_.Padding(Thickness{ 10, 0, 0, 3 });
        lobby_play_.CornerRadius(CornerRadius{ 3, 3, 3, 3 });
        lobby_play_.BorderThickness(Thickness{ 1, 1, 1, 1 });
        lobby_play_.BorderBrush(brush(Color{ 255, 118, 150, 204 }));
        lobby_play_.Background(shine);
        for (auto key : { L"ButtonBackground", L"ButtonBackgroundPointerOver", L"ButtonBackgroundPressed" }) lobby_play_.Resources().Insert(box_value(key), shine);
        for (auto key : { L"ButtonBorderBrushPointerOver", L"ButtonBorderBrushPressed" }) lobby_play_.Resources().Insert(box_value(key), brush(white));
        lobby_play_.Resources().Insert(box_value(L"ButtonBackgroundDisabled"), brush(Color{ 255, 120, 130, 150 }));
        lobby_play_.Click([this](auto&&, auto&&) { play_pressed(); });
        place(screen, lobby_play_, 1245, 776);

        // The client's chat bar along the bottom; where it has News, B leaves for the launcher.
        Controls::Border bar;
        bar.Width(1600);
        bar.Height(52);
        bar.Background(brush(Color{ 235, 14, 22, 38 }));
        place(screen, bar, 0, 848);
        auto back = Controls::Button();
        back.Content(game_text(L"B  Back to Retrora", 18, Color{ 255, 196, 204, 220 }, false));
        back.Height(34);
        back.Padding(Thickness{ 10, 0, 10, 2 });
        back.BorderThickness(Thickness{ 1, 1, 1, 1 });
        back.CornerRadius(CornerRadius{ 2, 2, 2, 2 });
        style_button(back, transparent, Color{ 255, 150, 160, 182 }, Color{ 255, 196, 204, 220 }, white);
        back.Click([this](auto&&, auto&&) { stop_game(); });
        place(screen, back, 1404, 857);

        // The friends box, top right, as the client has it; it opens the friends panel.
        lobby_friends_ = Controls::Button();
        auto friends_row = row(8);
        Controls::TextBlock people;
        people.Text(L"");
        people.FontFamily(Media::FontFamily(L"Segoe MDL2 Assets"));
        people.FontSize(20);
        people.Foreground(brush(white));
        people.VerticalAlignment(VerticalAlignment::Center);
        friends_row.Children().Append(people);
        lobby_friends_count_ = game_text(L"0", 20, white);
        lobby_friends_count_.VerticalAlignment(VerticalAlignment::Center);
        friends_row.Children().Append(lobby_friends_count_);
        lobby_friends_.Content(friends_row);
        lobby_friends_.MinWidth(76);
        lobby_friends_.Height(36);
        lobby_friends_.Padding(Thickness{ 8, 0, 10, 0 });
        lobby_friends_.BorderThickness(Thickness{ 2, 2, 2, 2 });
        lobby_friends_.CornerRadius(CornerRadius{ 0, 0, 0, 0 });
        style_button(lobby_friends_, Color{ 255, 20, 28, 48 }, Color{ 255, 90, 140, 220 }, white, white);
        lobby_friends_.Click([this](auto&&, auto&&) { show_friends(friends_panel_.Visibility() != Visibility::Visible); });
        place(screen, lobby_friends_, 1462, 17);
        place(screen, build_friends_panel(), 1130, 66);

        view.Child(screen);
        lobby_.Children().Append(view);
        return lobby_;
    }

    /// A button in the game's own style (the friends panel), not the launcher's.
    Controls::Button game_button(hstring const& caption, Color fill)
    {
        Controls::Button b;
        b.Content(game_text(caption, 16, white));
        b.Padding(Thickness{ 12, 4, 12, 5 });
        b.MinHeight(30);
        b.BorderThickness(Thickness{ 1, 1, 1, 1 });
        b.CornerRadius(CornerRadius{ 2, 2, 2, 2 });
        b.VerticalAlignment(VerticalAlignment::Center);
        style_button(b, fill, Color{ 255, 120, 160, 225 }, white, white);
        return b;
    }

    /// The friends panel: who you are friends with and whether they are on, requests to answer,
    /// and adding someone by name. The same friends as the Windows client and the website: one list
    /// per account, kept by Retrora.
    Controls::Border build_friends_panel()
    {
        friends_panel_ = Controls::Border();
        friends_panel_.Visibility(Visibility::Collapsed);
        friends_panel_.Width(450);
        friends_panel_.Height(776);
        friends_panel_.Background(brush(Color{ 245, 14, 22, 42 }));
        friends_panel_.BorderBrush(brush(Color{ 255, 90, 140, 220 }));
        friends_panel_.BorderThickness(Thickness{ 2, 2, 2, 2 });
        friends_panel_.Padding(Thickness{ 20, 16, 20, 16 });
        auto grid = rows({ autosize(), autosize(), autosize(), star(), autosize() });
        auto title = game_text(L"FRIENDS", 30, white);
        title.FontWeight(Windows::UI::Text::FontWeights::Bold());
        grid.Children().Append(title);

        auto add = columns({ star(), autosize() });
        add.Margin(Thickness{ 0, 14, 0, 6 });
        friend_name_ = Controls::TextBox();
        friend_name_.PlaceholderText(L"Player name");
        friend_name_.FontSize(17);
        friend_name_.MaxLength(64);
        friend_name_.IsSpellCheckEnabled(false);
        friend_name_.IsTextPredictionEnabled(false);
        friend_name_.Margin(Thickness{ 0, 0, 8, 0 });
        add.Children().Append(friend_name_);
        friend_add_ = game_button(L"Add friend", Color{ 255, 52, 96, 186 });
        friend_add_.Click([this](auto&&, auto&&) {
            auto name = trimmed(friend_name_.Text());
            if (!name.empty()) friend_action(hstring(name), L"request");
        });
        Controls::Grid::SetColumn(friend_add_, 1);
        add.Children().Append(friend_add_);
        Controls::Grid::SetRow(add, 1);
        grid.Children().Append(add);

        friends_status_ = game_text(L"", 15, Color{ 255, 205, 214, 230 }, false);
        friends_status_.TextWrapping(TextWrapping::Wrap);
        friends_status_.Margin(Thickness{ 0, 0, 0, 8 });
        Controls::Grid::SetRow(friends_status_, 2);
        grid.Children().Append(friends_status_);

        Controls::ScrollViewer scroll;
        friends_list_ = column(6);
        scroll.Content(friends_list_);
        Controls::Grid::SetRow(scroll, 3);
        grid.Children().Append(scroll);

        auto close = game_button(L"B  Close", Color{ 255, 30, 40, 64 });
        close.HorizontalAlignment(HorizontalAlignment::Right);
        close.Margin(Thickness{ 0, 10, 0, 0 });
        close.Click([this](auto&&, auto&&) { show_friends(false); });
        Controls::Grid::SetRow(close, 4);
        grid.Children().Append(close);
        friends_panel_.Child(grid);
        return friends_panel_;
    }

    void show_friends(bool on)
    {
        friends_panel_.Visibility(on ? Visibility::Visible : Visibility::Collapsed);
        if (on)
        {
            load_friends();
            friend_name_.Focus(FocusState::Programmatic);
        }
        else
        {
            lobby_friends_.Focus(FocusState::Programmatic);
        }
    }

    struct FriendRow
    {
        hstring name;
        hstring status; // accepted, incoming, outgoing
        bool online = false;
    };

    static std::vector<FriendRow> friend_rows(Json::JsonObject const& answer)
    {
        std::vector<FriendRow> rows;
        for (auto const& value : arr(answer, L"friends"))
        {
            auto entry = obj(value);
            if (!entry) continue;
            auto name = str(entry, L"display_name");
            if (name.empty()) name = str(entry, L"username");
            if (name.empty()) continue;
            rows.push_back({ name, str(entry, L"status"), flag(entry, L"online") });
        }
        return rows;
    }

    fire_and_forget load_friends()
    {
        auto self = get_strong();
        if (!signed_in())
        {
            friends_status_.Text(L"Sign in on Account to add friends. Friends are the same on Windows, Xbox and the website.");
            friends_list_.Children().Clear();
            lobby_friends_count_.Text(L"0");
            co_return;
        }
        auto answer = co_await authed(L"GET", L"/api/v1/friends", nullptr);
        friends_status_.Text(L"");
        if (status_of(answer) != 200)
        {
            friends_status_.Text(problem_of(answer));
            co_return;
        }
        render_friends(friend_rows(answer));
    }

    void render_friends(std::vector<FriendRow> const& rows)
    {
        friends_list_.Children().Clear();
        uint32_t on = 0;
        auto section = [&](wchar_t const* heading, auto keep) {
            bool first = true;
            for (auto const& row : rows)
            {
                if (!keep(row)) continue;
                if (first)
                {
                    auto head = game_text(heading, 15, Color{ 255, 150, 170, 205 });
                    head.Margin(Thickness{ 0, 10, 0, 2 });
                    friends_list_.Children().Append(head);
                    first = false;
                }
                friends_list_.Children().Append(friend_line(row));
            }
        };
        for (auto const& row : rows)
        {
            if (row.status == L"accepted" && row.online) ++on;
        }
        section(L"REQUESTS", [](FriendRow const& r) { return r.status == L"incoming"; });
        section(L"ONLINE", [](FriendRow const& r) { return r.status == L"accepted" && r.online; });
        section(L"OFFLINE", [](FriendRow const& r) { return r.status == L"accepted" && !r.online; });
        section(L"SENT", [](FriendRow const& r) { return r.status == L"outgoing"; });
        if (rows.empty() && friends_status_.Text().empty()) friends_status_.Text(L"No friends yet. Add a friend by their Retrora name; they can accept on Windows, Xbox or the website.");
        lobby_friends_count_.Text(to_hstring(on));
    }

    Controls::Grid friend_line(FriendRow const& entry)
    {
        auto line = columns({ star(), autosize() });
        line.Padding(Thickness{ 10, 6, 6, 6 });
        line.Background(brush(Color{ 255, 26, 38, 66 }));
        auto who = column(1);
        who.VerticalAlignment(VerticalAlignment::Center);
        who.Children().Append(game_text(entry.name, 18, white));
        hstring state = entry.status == L"incoming" ? hstring(L"Wants to be friends")
            : entry.status == L"outgoing"           ? hstring(L"Request sent")
            : entry.online                          ? hstring(L"Online")
                                                  : hstring(L"Offline");
        Color tint = entry.status == L"accepted" && entry.online ? Color{ 255, 100, 220, 120 } : Color{ 255, 150, 160, 182 };
        who.Children().Append(game_text(state, 14, tint, false));
        line.Children().Append(who);
        auto actions = row(6);
        auto name = entry.name;
        if (entry.status == L"incoming")
        {
            auto accept = game_button(L"Accept", Color{ 255, 40, 140, 80 });
            accept.Click([this, name](auto&&, auto&&) { friend_action(name, L"accept"); });
            auto decline = game_button(L"Decline", Color{ 255, 120, 40, 56 });
            decline.Click([this, name](auto&&, auto&&) { friend_action(name, L"reject"); });
            actions.Children().Append(accept);
            actions.Children().Append(decline);
        }
        else
        {
            auto remove = game_button(entry.status == L"outgoing" ? L"Cancel" : L"Remove", Color{ 255, 44, 52, 80 });
            remove.Click([this, name](auto&&, auto&&) { friend_action(name, L"remove"); });
            actions.Children().Append(remove);
        }
        Controls::Grid::SetColumn(actions, 1);
        line.Children().Append(actions);
        return line;
    }

    /// `request`, `accept`, `reject` or `remove`, by the other player's name.
    fire_and_forget friend_action(hstring name, hstring action)
    {
        auto self = get_strong();
        if (friends_busy_) co_return;
        if (!signed_in())
        {
            friends_status_.Text(L"Sign in on Account to add friends.");
            co_return;
        }
        friends_busy_ = true;
        friend_add_.IsEnabled(false);
        Json::JsonObject body;
        body.SetNamedValue(L"action", Json::JsonValue::CreateStringValue(action));
        auto encoded = Uri::EscapeComponent(name);
        auto answer = co_await authed(L"POST", L"/api/v1/friends/" + encoded, body);
        friends_busy_ = false;
        friend_add_.IsEnabled(true);
        if (status_of(answer) != 200)
        {
            friends_status_.Text(problem_of(answer));
            co_return;
        }
        if (action == L"request")
        {
            friend_name_.Text(L"");
            friends_status_.Text(L"Friend request sent to " + name + L".");
        }
        else if (action == L"accept")
        {
            friends_status_.Text(L"You and " + name + L" are friends.");
        }
        else
        {
            friends_status_.Text(L"");
        }
        render_friends(friend_rows(answer));
    }

    /// Tells Retrora this player is on (the same heartbeat the Windows launcher sends), so friends
    /// on Windows, Xbox and the website see them online. Every 25 seconds; a player counts as on
    /// for 60 seconds after one.
    fire_and_forget send_presence()
    {
        auto self = get_strong();
        if (!signed_in()) co_return;
        Json::JsonObject body;
        body.SetNamedValue(L"status", Json::JsonValue::CreateStringValue(!playing_ ? L"In Retrora on Xbox" : in_match_ ? L"In a match on Xbox" : L"In the lobby on Xbox"));
        co_await authed(L"POST", L"/api/v1/presence", body);
        if (playing_ && friends_panel_.Visibility() != Visibility::Visible) load_friends();
    }

    void start_heartbeat()
    {
        if (heartbeat_) return;
        heartbeat_ = DispatcherTimer();
        heartbeat_.Interval(std::chrono::seconds(25));
        heartbeat_.Tick([this](auto&&, auto&&) { send_presence(); });
        heartbeat_.Start();
        send_presence();
    }

    /// The shared match's address: Retrora's, unless this console was pointed at another server
    /// (LocalSettings `match_url`, for testing against a server of your own).
    /// Joins a friend's PC by its 6-letter code (empty: back to Retrora's servers).
    void set_friend_code(hstring const& typed)
    {
        std::wstring code;
        for (wchar_t c : std::wstring_view(typed))
        {
            if (iswalnum(c)) code.push_back(static_cast<wchar_t>(towupper(c)));
        }
        if (!code.empty() && code.size() != 6)
        {
            friend_state_.Text(L"A friend's code is 6 letters and numbers, from their Play with friends page.");
            return;
        }
        friend_code_ = hstring(code);
        friend_state_.Text(code.empty() ? hstring(L"Matches are on Retrora's servers.") : L"Your next match is on your friend's PC (code " + friend_code_ + L"). Press Play.");
    }

    hstring match_url() const
    {
        if (!friend_code_.empty()) return L"wss://retrora.org/relay/match/" + friend_code_;
        auto value = Storage::ApplicationData::Current().LocalSettings().Values().TryLookup(L"match_url");
        auto custom = value ? unbox_value_or<hstring>(value, hstring{}) : hstring{};
        return custom.empty() ? hstring(L"wss://retrora.org/match/") : custom;
    }

    static int64_t seconds_now()
    {
        return static_cast<int64_t>(GetTickCount64() / 1000);
    }

    void show_matchmaking(bool on)
    {
        matchmaking_.Visibility(on ? Visibility::Visible : Visibility::Collapsed);
        matchmaking_text_.Text(L"Waiting for server...");
        lobby_play_caption_.Text(on ? L"Cancel" : L"Play");
        lobby_ready_.Text(on ? L"Ready" : L"Not Ready");
        lobby_ready_.Foreground(brush(on ? Color{ 255, 110, 200, 60 } : Color{ 255, 240, 96, 96 }));
    }

    /// Play: the shared online match (the one the website and Windows players are in), as the real
    /// client matchmakes; Cancel while it waits. Without an account, or when the match server does
    /// not take the player, it is a solo match against bots instead, and the line says why (the
    /// website does the same).
    fire_and_forget play_pressed()
    {
        auto self = get_strong();
        if (joining_)
        {
            cancel_join();
            co_return;
        }
        if (!signed_in())
        {
            start_match(L"Playing against bots: sign in on Account to play online with others.");
            co_return;
        }
        joining_ = true;
        game_error_.Text(L"");
        show_matchmaking(true);
        if (access_.empty()) co_await renew();
        if (!joining_) co_return;
        if (access_.empty())
        {
            joining_ = false;
            show_matchmaking(false);
            start_match(L"Playing against bots: Retrora could not sign you in to the match server.");
            co_return;
        }
        Json::JsonObject command;
        command.SetNamedValue(L"cmd", Json::JsonValue::CreateStringValue(L"online"));
        command.SetNamedValue(L"url", Json::JsonValue::CreateStringValue(match_url()));
        command.SetNamedValue(L"token", Json::JsonValue::CreateStringValue(access_));
        command.SetNamedValue(L"mode", Json::JsonValue::CreateStringValue(L"solo"));
        auto refused = engine_.run(utf8(command.Stringify()));
        if (!refused.empty())
        {
            joining_ = false;
            show_matchmaking(false);
            start_match(L"Playing against bots: online play could not start (" + wide(refused) + L").");
            co_return;
        }
        join_started_ = seconds_now();
        send_presence();
    }

    void cancel_join()
    {
        joining_ = false;
        engine_.run(R"({"cmd":"leave"})");
        show_matchmaking(false);
        lobby_play_.Focus(FocusState::Programmatic);
    }

    /// While matchmaking: in once the server welcomes the player; back to bots if it does not
    /// within 8 seconds, or says no.
    void watch_join()
    {
        Json::JsonObject status{ nullptr };
        if (!Json::JsonObject::TryParse(wide(engine_.ask("online")), status)) return;
        if (flag(status, L"welcomed"))
        {
            joining_ = false;
            online_ = true;
            in_match_ = true;
            paused_ = false;
            engine_.run(R"({"cmd":"lobby","on":false})");
            show_matchmaking(false);
            lobby_.Visibility(Visibility::Collapsed);
            ended_.Visibility(Visibility::Collapsed);
            hud_.Visibility(Visibility::Visible);
            show_friends(false);
            send_presence();
            return;
        }
        auto reason = str(status, L"error");
        if (reason.empty()) reason = str(status, L"reason");
        bool closed = str(status, L"state") == L"closed";
        bool slow = seconds_now() - join_started_ >= 8;
        if (closed || slow)
        {
            joining_ = false;
            engine_.run(R"({"cmd":"leave"})");
            show_matchmaking(false);
            hstring why = !reason.empty() ? reason : closed ? hstring(L"the match server closed the connection") : hstring(L"the match server did not answer");
            start_match(L"Playing against bots: " + why + L".");
        }
        else
        {
            matchmaking_text_.Text(str(status, L"state") == L"open" ? L"Joining the match..." : L"Waiting for server...");
        }
    }

    uint32_t pixel(double dips) const
    {
        auto scale = panel_ ? panel_.CompositionScaleX() : 1.0f;
        return static_cast<uint32_t>(std::max(1.0, dips * scale));
    }

    // ------------------------------------------------------------------ navigation

    void show_page(int index)
    {
        if (index < 0 || index >= PageCount) return;
        page_ = index;
        for (int i = 0; i < PageCount; ++i)
        {
            bool on = i == index;
            pages_[i].Visibility(on ? Visibility::Visible : Visibility::Collapsed);
            set_nav(nav_[i], on);
        }
        if (index == MyBuilds) render_library();
        if (index == Browse) render_browse();
        if (index == Account) show_user();
        nav_[index].Focus(FocusState::Programmatic);
    }

    void choose_game(int game)
    {
        game_tab_ = game;
        season_choice_ = 0;
        for (int i = 0; i < GameCount; ++i) set_nav(game_nav_[i], i == game);
        render_library();
        render_browse();
    }

    void on_key(Input::KeyRoutedEventArgs const& args)
    {
        if (playing_ || shell_.Visibility() != Visibility::Visible || dialog_open_) return;
        using Windows::System::VirtualKey;
        if (args.Key() == VirtualKey::GamepadLeftShoulder)
        {
            show_page((page_ + PageCount - 1) % PageCount);
            args.Handled(true);
        }
        else if (args.Key() == VirtualKey::GamepadRightShoulder)
        {
            show_page((page_ + 1) % PageCount);
            args.Handled(true);
        }
    }

    void go_back()
    {
        if (playing_)
        {
            if (friends_panel_.Visibility() == Visibility::Visible) show_friends(false);
            else if (joining_) cancel_join();
            else if (!in_match_) stop_game();
            else if (ended_.Visibility() == Visibility::Visible) leave_match();
            else set_paused(!paused_);
        }
        else if (setup_.Visibility() == Visibility::Visible)
        {
            if (setup_step_ > 0) show_setup(setup_step_ - 1);
        }
        else if (shell_.Visibility() == Visibility::Visible && page_ != MyBuilds)
        {
            show_page(MyBuilds);
        }
    }

    void say(hstring const& line)
    {
        status_bar_.Text(line);
    }

    // ------------------------------------------------------------------ the Retrora service

    IAsyncOperation<Json::JsonObject> api(hstring method, hstring url, Json::JsonObject body, bool with_token)
    {
        auto self = get_strong();
        Json::JsonObject answer;
        int status = 0;
        try
        {
            Http::HttpRequestMessage request{ Http::HttpMethod{ method }, Uri{ url } };
            if (with_token && !access_.empty())
            {
                request.Headers().Authorization(Http::Headers::HttpCredentialsHeaderValue(L"Bearer", access_));
            }
            if (body)
            {
                request.Content(Http::HttpStringContent(body.Stringify(), Storage::Streams::UnicodeEncoding::Utf8, L"application/json"));
            }
            auto response = co_await client_.SendRequestAsync(request);
            status = static_cast<int>(response.StatusCode());
            auto reply = co_await response.Content().ReadAsStringAsync();
            Json::JsonObject parsed{ nullptr };
            Json::JsonArray list{ nullptr };
            if (Json::JsonObject::TryParse(reply, parsed)) answer = parsed;
            else if (Json::JsonArray::TryParse(reply, list)) answer.SetNamedValue(L"_items", list);
        }
        catch (hresult_error const& error)
        {
            answer.SetNamedValue(L"_network", Json::JsonValue::CreateStringValue(error.message()));
        }
        answer.SetNamedValue(L"_status", Json::JsonValue::CreateNumberValue(status));
        co_return answer;
    }

    /// A call as the signed-in player; an expired access token is renewed once and the call repeated.
    IAsyncOperation<Json::JsonObject> authed(hstring method, hstring path, Json::JsonObject body)
    {
        auto self = get_strong();
        auto sent_with = access_;
        auto answer = co_await api(method, hstring(api_root) + path, body, true);
        if (status_of(answer) == 401 && !refresh_.empty())
        {
            // Another call may have renewed the session meanwhile; then its token is simply used.
            bool renewed = access_ != sent_with || co_await renew();
            if (renewed) answer = co_await api(method, hstring(api_root) + path, body, true);
        }
        co_return answer;
    }

    IAsyncOperation<bool> renew()
    {
        auto self = get_strong();
        if (refresh_.empty()) co_return false;
        auto sent = refresh_;
        Json::JsonObject body;
        body.SetNamedValue(L"refresh", Json::JsonValue::CreateStringValue(sent));
        auto answer = co_await api(L"POST", hstring(api_root) + L"/api/v1/auth/refresh", body, false);
        if (status_of(answer) == 200 && !str(answer, L"access").empty())
        {
            adopt(str(answer, L"access"), str(answer, L"refresh"), str(answer, L"username"));
            co_return true;
        }
        if (refresh_ != sent) co_return true; // rotated by a call that raced this one
        if (status_of(answer) == 401 || status_of(answer) == 403)
        {
            forget_session();
            show_user();
            say(L"Your sign-in ended (" + problem_of(answer) + L"). Sign in again on Account.");
        }
        co_return false;
    }

    bool signed_in() const
    {
        return !user_.empty() && !refresh_.empty();
    }

    void adopt(hstring const& access, hstring const& refresh, hstring const& username)
    {
        access_ = access;
        if (!refresh.empty()) refresh_ = refresh;
        if (!username.empty()) user_ = username;
        save_session();
        show_user();
    }

    /// Who is signed in, everywhere it shows: the header pill, the sidebar, the Account page.
    void show_user()
    {
        bool in = signed_in();
        header_pills_.Children().Clear();
        header_pills_.Children().Append(in ? pill(L"signed in as " + user_, royal_blue_bright) : pill(L"not signed in", text_dim));
        lobby_name_.Text(in ? user_ : hstring(L"Player"));
        account_state_.Children().Clear();
        // Settings > Fortnite chosen before signing in go to the account now; otherwise the account's are shown.
        if (in && gameplay_pending_) save_gameplay();
        else if (in) load_gameplay();
        if (in)
        {
            account_state_.Children().Append(centred(text(L"Signed in", body, ok_green)));
            account_state_.Children().Append(centred(text(user_, body, royal_blue)));
            auto sign_out = small_button(L"Sign out");
            sign_out.Click([this](auto&&, auto&&) { sign_out_now(); });
            account_state_.Children().Append(sign_out);
        }
        else
        {
            account_state_.Children().Append(muted(L"Not signed in. Builds launch as “Player” until you do."));
        }
    }

    void save_session()
    {
        try
        {
            Windows::Security::Credentials::PasswordVault vault;
            clear_vault(vault);
            if (!refresh_.empty() && !user_.empty())
            {
                vault.Add(Windows::Security::Credentials::PasswordCredential(vault_resource, user_, refresh_));
            }
        }
        catch (...)
        {
            // Without the vault the session lasts until the app closes; signing in still works.
        }
    }

    static void clear_vault(Windows::Security::Credentials::PasswordVault const& vault)
    {
        try
        {
            for (auto const& saved : vault.FindAllByResource(vault_resource)) vault.Remove(saved);
        }
        catch (...)
        {
            // FindAllByResource throws when nothing is saved.
        }
    }

    bool load_session()
    {
        try
        {
            Windows::Security::Credentials::PasswordVault vault;
            auto saved = vault.FindAllByResource(vault_resource);
            if (saved.Size() == 0) return false;
            auto credential = saved.GetAt(0);
            credential.RetrievePassword();
            user_ = credential.UserName();
            refresh_ = credential.Password();
            return !refresh_.empty();
        }
        catch (...)
        {
            return false;
        }
    }

    void forget_session()
    {
        access_ = {};
        refresh_ = {};
        user_ = {};
        try
        {
            clear_vault(Windows::Security::Credentials::PasswordVault());
        }
        catch (...)
        {
        }
    }

    // ------------------------------------------------------------------ starting up and signing in

    fire_and_forget boot()
    {
        auto self = get_strong();
        show_user();
        for (int i = 0; i < GameCount; ++i) set_nav(game_nav_[i], i == game_tab_);
        load_catalog();
        start_heartbeat();
#ifdef RETRORA_UI_PREVIEW
        // Screenshot builds only (never packaged): the setup step by step, every page, then Play
        // on a build the test put in LocalState\builds\1.8.1 and a solo match.
        set_installed(L"1.8.1", true);
        auto dispatcher = Window::Current().Dispatcher();
        show_page(MyBuilds);
        show_setup(0);
        for (int step = 1; step < SetupSteps; ++step)
        {
            co_await resume_after(std::chrono::seconds(6));
            co_await resume_foreground(dispatcher);
            show_setup(step);
        }
        co_await resume_after(std::chrono::seconds(6));
        co_await resume_foreground(dispatcher);
        finish_setup();
        for (int i = 1; i <= PageCount; ++i)
        {
            co_await resume_after(std::chrono::seconds(6));
            co_await resume_foreground(dispatcher);
            if (i < PageCount) show_page(i);
            else show_settings_tab(1);
        }
        co_await resume_after(std::chrono::seconds(6));
        co_await resume_foreground(dispatcher);
        play_build(L"1.8.1");
        co_await resume_after(std::chrono::seconds(45));
        co_await resume_foreground(dispatcher);
        if (playing_ && !in_match_) play_pressed();
        co_return;
#else
        bool had_session = load_session();
        if (setup_needed())
        {
            show_page(MyBuilds);
            show_setup(0);
        }
        else
        {
            show_page(MyBuilds);
        }
        if (!had_session) co_return;
        show_user();
        say(L"Signing in as " + user_ + L"...");
        bool ok = co_await renew();
        if (ok) say(L"Signed in as " + user_);
        else if (signed_in()) say(L"Could not reach Retrora. Builds you downloaded still play.");
#endif
    }

    /// Sign in or create an account, from the Account page or the setup (do_sign_in and
    /// do_register on Windows). The outcome goes to the status line, as on Windows.
    fire_and_forget submit_signin(hstring typed_name, hstring password, bool creating)
    {
        auto self = get_strong();
        if (busy_) co_return;
        auto name = trimmed(typed_name);
        if (name.size() < 3)
        {
            say(L"Username needs at least 3 characters.");
            co_return;
        }
        if (password.size() < 8)
        {
            say(L"Password needs at least 8 characters.");
            co_return;
        }
        busy_ = true;
        update_account_buttons();
        if (setup_step_ == 1) render_setup(false);
        say(creating ? L"Creating your account..." : L"Signing in...");
        Json::JsonObject body;
        body.SetNamedValue(L"username", Json::JsonValue::CreateStringValue(name));
        body.SetNamedValue(L"password", Json::JsonValue::CreateStringValue(password));
        auto answer = co_await api(L"POST", hstring(api_root) + (creating ? L"/api/v1/auth/register" : L"/api/v1/auth/login"), body, false);
        busy_ = false;
        if (status_of(answer) == 200 && !str(answer, L"access").empty())
        {
            password_.Password(L"");
            setup_pass_.Password(L"");
            adopt(str(answer, L"access"), str(answer, L"refresh"), str(answer, L"username").empty() ? hstring(name) : str(answer, L"username"));
            say(creating ? L"Account created and signed in as " + user_ : L"Signed in as " + user_);
        }
        else
        {
            say(problem_of(answer));
        }
        update_account_buttons();
        if (setup_step_ == 1) render_setup(false);
    }

    void sign_out_now()
    {
        forget_session();
        bots_account_ = {};
        show_user();
        say(L"Signed out. Downloaded builds stay on this Xbox.");
    }

    // ------------------------------------------------------------------ My builds

    static hstring installed_key(hstring const& version) { return L"installed:" + version; }

    bool installed(hstring const& version) const
    {
        for (auto const& build : builds_)
        {
            if (build.key == version && build.playable && build.files_url.empty() && build.mirrors.empty())
            {
                return true;
            }
        }
        auto value = Storage::ApplicationData::Current().LocalSettings().Values().TryLookup(installed_key(version));
        return value && unbox_value_or<bool>(value, false);
    }

    void set_installed(hstring const& version, bool on)
    {
        auto values = Storage::ApplicationData::Current().LocalSettings().Values();
        if (on) values.Insert(installed_key(version), box_value(true));
        else values.Remove(installed_key(version));
    }

    uint32_t installed_count() const
    {
        uint32_t count = 0;
        for (auto const& build : builds_)
        {
            if (installed(build.key)) ++count;
        }
        return count;
    }

    /// The figures and counts that change as builds come and go.
    void update_counts()
    {
        auto count = installed_count();
        stat_builds_.Text(to_hstring(count));
        stat_downloading_.Text(downloading_.empty() ? L"0" : L"1");
        stat_running_.Text(playing_ ? L"1" : L"0");
        stat_game_.Text(game_names[game_tab_]);
        side_count_.Text(count == 1 ? hstring(L"1 build installed") : to_hstring(count) + L" builds installed");
        status_jobs_.Text(downloading_.empty() ? hstring{} : hstring(L"1 job(s) running"));
    }

    void render_library()
    {
        library_rows_.Children().Clear();
        Flow list{ library_rows_ };
        Controls::Button first{ nullptr };
        bool any = false;
        for (auto const& build : builds_)
        {
            if (build.game != game_tab_) continue;
            if (!installed(build.key)) continue;
            any = true;
            hstring key = build.key;
            auto line = columns({ star(), autosize() });
            auto details = column(8);
            details.VerticalAlignment(VerticalAlignment::Center);
            details.Children().Append(text(build.label, 16, text_color));
            details.Children().Append(muted(build.playable ? L"Version " + key + L"  ·  " + build.detail : L"Version " + build.name + L"  ·  " + build.detail));
            if (!build.playable)
            {
                details.Children().Append(label(L"A console in Developer Mode cannot run an Xbox package yet."));
            }
            line.Children().Append(details);

            // Play is the one prominent action; the rest live in a menu.
            auto actions = row(8);
            actions.VerticalAlignment(VerticalAlignment::Center);
            auto play = primary(L"Play");
            play.MinWidth(110);
            play.MinHeight(34);
            play.IsEnabled(build.playable);
            play.Click([this, key](auto&&, auto&&) { play_build(key); });
            auto more = plain(L"More");
            Controls::MenuFlyout menu;
            Controls::MenuFlyoutItem check;
            check.Text(L"Check this build");
            check.FontFamily(ui_font());
            check.Click([this, key](auto&&, auto&&) { download(key); });
            Controls::MenuFlyoutItem remove;
            remove.Text(L"Remove from library");
            remove.FontFamily(ui_font());
            remove.Foreground(brush(danger));
            remove.Click([this, key](auto&&, auto&&) { remove_build(key); });
            menu.Items().Append(check);
            menu.Items().Append(Controls::MenuFlyoutSeparator());
            menu.Items().Append(remove);
            more.Flyout(menu);
            actions.Children().Append(play);
            actions.Children().Append(more);
            Controls::Grid::SetColumn(actions, 1);
            line.Children().Append(actions);
            list.add(card(line));
            if (!first) first = build.playable ? play : more;
        }
        if (!any)
        {
            empty_state(list, L"No " + hstring(game_names[game_tab_]) + L" builds yet", L"Download one from Browse.");
        }
        page_focus_[MyBuilds] = first;
        update_counts();
    }

    fire_and_forget remove_build(hstring version)
    {
        auto self = get_strong();
        if (dialog_open_ || downloading_ == version) co_return;
        // Unlike Windows, removing a build here deletes its files (the console has no other copy
        // to keep), so it asks first.
        Controls::ContentDialog dialog;
        dialog.Title(box_value(L"Remove " + version + L"?"));
        dialog.Content(box_value(L"The build's files are deleted from this Xbox. You can download it again from Browse."));
        dialog.PrimaryButtonText(L"Remove");
        dialog.CloseButtonText(L"Cancel");
        dialog.DefaultButton(Controls::ContentDialogButton::Close);
        dialog_open_ = true;
        auto choice = co_await dialog.ShowAsync();
        dialog_open_ = false;
        if (choice != Controls::ContentDialogResult::Primary) co_return;
        set_installed(version, false);
        try
        {
            auto builds = co_await Storage::ApplicationData::Current().LocalFolder().CreateFolderAsync(L"builds", Storage::CreationCollisionOption::OpenIfExists);
            auto folder = co_await builds.GetFolderAsync(version);
            co_await folder.DeleteAsync(Storage::StorageDeleteOption::PermanentDelete);
        }
        catch (...)
        {
        }
        say(L"Removed " + version + L" from the library.");
        render_library();
    }

    IAsyncOperation<uint64_t> free_space()
    {
        auto self = get_strong();
        try
        {
            auto props = co_await Storage::ApplicationData::Current().LocalFolder().Properties().RetrievePropertiesAsync(std::vector<hstring>{ L"System.FreeSpace" });
            auto value = props.TryLookup(L"System.FreeSpace");
            co_return value ? unbox_value_or<uint64_t>(value, 0) : 0;
        }
        catch (...)
        {
            co_return 0;
        }
    }

    // ------------------------------------------------------------------ Browse and downloads

    void render_browse()
    {
        browse_rows_.Children().Clear();
        progress_bar_ = nullptr;
        progress_text_ = nullptr;
        progress_speed_ = nullptr;
        for (int i = 0; i < GameCount; ++i) set_segment(browse_games_[i], i == game_tab_);
        search_clear_.Visibility(search_.Text().empty() ? Visibility::Collapsed : Visibility::Visible);

        // The season groups for this game, each with how many builds it holds.
        std::vector<std::pair<std::wstring, uint32_t>> groups;
        for (auto const& build : builds_)
        {
            if (build.game != game_tab_) continue;
            auto found = std::find_if(groups.begin(), groups.end(), [&](auto const& g) { return g.first == std::wstring_view(build.group); });
            if (found == groups.end()) groups.emplace_back(build.group, 1);
            else ++found->second;
        }
        uint32_t total = 0;
        for (auto const& g : groups) total += g.second;
        if (season_choice_ > static_cast<int>(groups.size())) season_choice_ = 0;
        season_label_.Text(game_tab_ == Fortnite ? L"SEASON" : L"ERA");
        auto show_groups = groups.empty() ? Visibility::Collapsed : Visibility::Visible;
        season_label_.Visibility(show_groups);
        season_frame_.Visibility(show_groups);
        filling_seasons_ = true;
        season_.Items().Clear();
        season_.Items().Append(box_value(L"All  ·  " + to_hstring(total)));
        season_groups_.clear();
        for (auto const& [group, n] : groups)
        {
            season_.Items().Append(box_value(hstring(group) + L"  ·  " + to_hstring(n)));
            season_groups_.push_back(group);
        }
        season_.SelectedIndex(season_choice_);
        filling_seasons_ = false;

        Flow list{ browse_rows_ };
        if (groups.empty())
        {
            empty_state(list, L"No Roblox builds for Xbox", L"Roblox clients need Windows. Retrora for Xbox plays Fortnite builds.");
            return;
        }
        auto needle = lower(search_.Text());
        std::wstring filter = season_choice_ > 0 ? season_groups_[season_choice_ - 1] : std::wstring{};
        std::vector<Build const*> matches;
        for (auto const& build : builds_)
        {
            if (build.game != game_tab_) continue;
            if (!filter.empty() && filter != std::wstring_view(build.group)) continue;
            if (!needle.empty() && lower(build.name).find(needle) == std::wstring::npos) continue;
            matches.push_back(&build);
        }
        auto n = static_cast<uint32_t>(matches.size());
        list.add(muted(count_noun(n, L"build") + (n == 1 ? L" matches" : L" match")));
        if (std::any_of(matches.begin(), matches.end(), [](Build const* b) { return !b->playable; }))
        {
            list.add(label(L"Xbox One and Xbox Series packages download to this Xbox, but a console in Developer Mode cannot run them yet."));
        }
        list.space(4);
        for (auto build : matches)
        {
            list.add(browse_card(*build));
            list.space(6);
        }
        show_download();
    }

    bool compatible(Build const& build) const
    {
        if (build.playable) return true;
        std::wstring_view name = build.name;
        for (auto const& v : compat_versions_)
        {
            if (name.size() >= v.size() && name.substr(0, v.size()) == v && (name.size() == v.size() || (!iswdigit(name[v.size()]) && name[v.size()] != L'.'))) return true;
        }
        return false;
    }

    /// The published compatibility list, read once at start; Browse redraws when it arrives.
    fire_and_forget load_compat()
    {
        auto self = get_strong();
        auto answer = co_await api(L"GET", L"https://retrora.org/downloads/compat.json", nullptr, false);
        if (status_of(answer) != 200 || !answer.HasKey(L"fortnite")) co_return;
        compat_versions_.clear();
        for (auto const& value : answer.GetNamedArray(L"fortnite"))
        {
            auto entry = value.GetObject();
            bool xbox = !entry.HasKey(L"platforms");
            if (entry.HasKey(L"platforms"))
            {
                for (auto const& p : entry.GetNamedArray(L"platforms"))
                {
                    std::wstring platform{ p.GetString() };
                    if (platform.rfind(L"xbox", 0) == 0) xbox = true;
                }
            }
            if (xbox) compat_versions_.emplace_back(entry.GetNamedString(L"version", L""));
        }
        render_browse();
    }

    /// **The app's own remote update** (the owner, 2026-10-31: "make sure you can do remote updates on all platforms including
    /// consoles"). `retrora.org/downloads/xbox/latest.json` (written by xbox\build.ps1) names the newest package and its
    /// dependencies; a newer one than this app shows the sidebar's Update button. Only packages on retrora.org are followed. A
    /// build made with `build.ps1 -NoRemoteUpdates` (Retrora Manual Update) only says that a newer one is out, and where to get it. The builds list
    /// and the compatibility list are read from the site on every start in both kinds, so they never need an app update.
    fire_and_forget load_app_update()
    {
        auto self = get_strong();
        auto answer = co_await api(L"GET", L"https://retrora.org/downloads/xbox/latest.json", nullptr, false);
        if (status_of(answer) != 200) co_return;
        std::wstring url{ str(answer, L"url") };
        if (url.rfind(L"https://retrora.org/downloads/xbox/", 0) != 0 || !newer_than_this_app(str(answer, L"version"))) co_return;
#ifdef RETRORA_NO_REMOTE_UPDATES
        // Manual Update: told, never installed (the owner, 2026-11-01: "make sure it can auto check if there is a new version").
        manual_note_.Text(L"Version " + str(answer, L"version") + L" is out. Install it from retrora.org/xbox-downloads.");
        say(L"A new Retrora for Xbox is out. This is Manual Update: install it from retrora.org/xbox-downloads.");
        co_return;
#else
        update_url_ = hstring(url);
        update_dependencies_.clear();
        if (answer.HasKey(L"dependencies"))
        {
            for (auto const& value : answer.GetNamedArray(L"dependencies"))
            {
                if (value.ValueType() != Json::JsonValueType::String) continue;
                std::wstring dependency{ value.GetString() };
                if (dependency.rfind(L"https://retrora.org/downloads/xbox/", 0) == 0) update_dependencies_.emplace_back(dependency);
            }
        }
        update_button_.Visibility(Visibility::Visible);
        say(L"A new Retrora for Xbox is ready. Select Update Retrora in the sidebar.");
#endif
    }

    /// Whether `published` (four numbers, `1.3.14.0`) is a later version than the running package.
    static bool newer_than_this_app(hstring const& published)
    {
        unsigned parts[4]{};
        if (swscanf_s(published.c_str(), L"%u.%u.%u.%u", &parts[0], &parts[1], &parts[2], &parts[3]) != 4) return false;
        auto v = Windows::ApplicationModel::Package::Current().Id().Version();
        unsigned running[4]{ v.Major, v.Minor, v.Build, v.Revision };
        for (int i = 0; i < 4; ++i)
        {
            if (parts[i] != running[i]) return parts[i] > running[i];
        }
        return false;
    }

#ifndef RETRORA_NO_REMOTE_UPDATES
    /// Installs the published package over this one; Windows closes the app when it is done and the new one starts from the
    /// dashboard. A console that refuses (Developer Mode can keep apps from installing packages) gets the address to install by hand.
    fire_and_forget install_app_update()
    {
        auto self = get_strong();
        if (update_url_.empty()) co_return;
        update_button_.IsEnabled(false);
        say(L"Updating Retrora. It closes when the update is installed; open it again from My games & apps.");
        hstring failure;
        try
        {
            std::vector<Uri> dependencies;
            for (auto const& d : update_dependencies_) dependencies.emplace_back(d);
            Windows::Management::Deployment::PackageManager manager;
            auto result = co_await manager.AddPackageAsync(Uri{ update_url_ }, std::move(dependencies),
                Windows::Management::Deployment::DeploymentOptions::ForceApplicationShutdown);
            if (FAILED(result.ExtendedErrorCode())) failure = result.ErrorText();
        }
        catch (hresult_error const& error)
        {
            failure = error.message();
        }
        if (!failure.empty())
        {
            update_button_.IsEnabled(true);
            say(L"This Xbox did not install the update itself (" + failure + L"). Install " + update_url_ + L" in the Xbox Device Portal.");
        }
    }
#endif

    Controls::Border browse_card(Build const& build)
    {
        hstring version = build.key;
        Flow inside;
        auto line = columns({ star(), autosize() });
        line.MinHeight(58);

        // The season leads: it is what someone is actually looking for.
        auto details = column(4);
        details.VerticalAlignment(VerticalAlignment::Center);
        auto title = row(8);
        title.Children().Append(text(build.group, 15, royal_purple));
        auto name = muted(build.name, small_text);
        name.VerticalAlignment(VerticalAlignment::Center);
        title.Children().Append(name);
        // Whether Retrora plays it, as Windows' Browse says: the engine's own builds, and what the published list adds.
        auto tag = compatible(build) ? pill(L"Compatible", ok_green) : pill(L"Not compatible", text_faint);
        tag.VerticalAlignment(VerticalAlignment::Center);
        title.Children().Append(tag);
        details.Children().Append(title);
        std::wstring parts;
        for (auto const& part : { build.date, build.detail })
        {
            if (part.empty()) continue;
            if (!parts.empty()) parts += L"  ·  ";
            parts += part;
        }
        if (!parts.empty()) details.Children().Append(muted(hstring(parts), small_text));
        line.Children().Append(details);

        auto actions = row(8);
        actions.VerticalAlignment(VerticalAlignment::Center);
        bool active = downloading_ == version;
        if (active && download_paused_)
        {
            actions.Children().Append(centred(muted(L"Paused", small_text)));
            auto resume = primary(L"Resume");
            resume.Click([this](auto&&, auto&&) { resume_download(); });
            auto cancel = plain(L"Cancel");
            cancel.Click([this](auto&&, auto&&) { cancel_download(); });
            actions.Children().Append(resume);
            actions.Children().Append(cancel);
        }
        else if (active)
        {
            auto pause = plain(L"Pause");
            pause.Click([this](auto&&, auto&&) { pause_download(); });
            auto cancel = plain(L"Cancel");
            cancel.Click([this](auto&&, auto&&) { cancel_download(); });
            actions.Children().Append(pause);
            actions.Children().Append(cancel);
        }
        else if (installed(version))
        {
            actions.Children().Append(centred(muted(build.playable ? L"Installed" : L"Downloaded")));
        }
        else
        {
            auto get = primary(download_failed_ == version ? L"Retry" : L"Download");
            get.IsEnabled(downloading_.empty());
            get.Click([this, version](auto&&, auto&&) { download(version); });
            actions.Children().Append(get);
        }
        Controls::Grid::SetColumn(actions, 1);
        line.Children().Append(actions);
        inside.add(line);

        if (active)
        {
            inside.space(6);
            progress_bar_ = progress_bar();
            inside.add(progress_bar_);
            auto under = row(8);
            progress_text_ = muted(L"Checking the build's file list...", small_text);
            progress_speed_ = muted(L"", small_text);
            under.Children().Append(progress_text_);
            under.Children().Append(progress_speed_);
            inside.add(under);
        }
        if (download_failed_ == version && !active)
        {
            inside.space(6);
            bool room = std::wstring_view(download_reason_).find(L"free") != std::wstring_view::npos;
            inside.add(text(room ? L"Not enough storage. Free space on the console, then retry." : L"Download failed. Retry to resume where it stopped.", small_text, danger));
            inside.add(muted(download_reason_, small_text));
        }
        return card(inside.panel);
    }

    void show_download()
    {
        update_counts();
        if (downloading_.empty() || !progress_bar_) return;
        auto got = download_done_ + download_current_;
        auto total = download_total_ + download_extra_total_;
        if (total == 0)
        {
            progress_text_.Text(L"Checking download mirrors...");
            return;
        }
        set_progress(progress_bar_, static_cast<double>(got) / static_cast<double>(total));
        progress_text_.Text(hstring(download_paused_ ? L"Paused" : L"Downloading") + L"  " + bytes(got) + L" / " + bytes(total));
        auto now = GetTickCount64();
        if (speed_at_ == 0 || got < speed_bytes_)
        {
            speed_at_ = now;
            speed_bytes_ = got;
        }
        else if (now - speed_at_ >= 1000)
        {
            speed_ = static_cast<double>(got - speed_bytes_) * 1000.0 / static_cast<double>(now - speed_at_);
            speed_at_ = now;
            speed_bytes_ = got;
        }
        progress_speed_.Text(!download_paused_ && speed_ > 0 ? bytes(static_cast<uint64_t>(speed_)) + L"/s" : hstring{});
    }

    std::optional<Build> find_build(hstring const& key) const
    {
        for (auto const& build : builds_)
        {
            if (key == build.key) return build;
        }
        return std::nullopt;
    }

    /// One file of a download: where it can come from, and whether a copy already there counts.
    struct Wanted
    {
        hstring name;
        uint64_t size = 0; // 0: not known until the server says
        std::vector<hstring> urls;
        bool keep_if_present = true;
    };

    /// Downloads a build into LocalState\builds\<key>, one file at a time: an engine build's paks
    /// (a file already there at its full size is kept, so this is also how a build is checked and
    /// resumed), or an Xbox package from the first of its mirrors that answers. A download the
    /// system was still running from an earlier session is picked up, not restarted.
    fire_and_forget download(hstring version)
    {
        auto self = get_strong();
        auto found = find_build(version);
        if (!found || !downloading_.empty()) co_return;
        auto build = *found;
        downloading_ = version;
        download_cancelled_ = false;
        download_paused_ = false;
        download_failed_ = {};
        download_reason_ = {};
        download_done_ = download_total_ = download_current_ = download_extra_total_ = 0;
        speed_at_ = speed_bytes_ = 0;
        speed_ = 0;
        say(L"Downloading " + build.name);
        render_browse();
        render_library();
        hstring failure;
        try
        {
            std::vector<Wanted> wanted;
            if (!build.files_url.empty())
            {
                auto manifest_answer = co_await api(L"GET", build.files_url + L"manifest.json", nullptr, false);
                auto files = arr(manifest_answer, L"files");
                if (status_of(manifest_answer) != 200 || files.Size() == 0)
                    throw hresult_error(E_FAIL, L"Could not read the build's file list from retrora.org (" + build.files_url + L"manifest.json). Check the network and try again.");
                for (auto const& value : files)
                {
                    auto file = obj(value);
                    auto name = str(file, L"name");
                    if (!safe_file_name(name)) throw hresult_error(E_FAIL, L"The build's file list names a file that is not allowed.");
                    wanted.push_back({ name, static_cast<uint64_t>(num(file, L"size")), { build.files_url + name }, true });
                }
                for (auto const& extra : build.extras) wanted.push_back({ extra, 0, { build.files_url + extra }, true });
            }
            else if (build.playable && build.mirrors.empty())
            {
                // Built-in engine build (e.g. Roblox Xbox 2016 / Xbox 360 demo): no external files needed.
            }
            else
            {
                if (build.mirrors.empty()) throw hresult_error(E_FAIL, L"This build has no download address.");
                wanted.push_back({ file_name_of(build.mirrors.front()), 0, build.mirrors, false });
            }
            for (auto const& file : wanted) download_total_ += file.size;
            auto free = co_await free_space();
            if (free && download_total_ && free < download_total_)
            {
                throw hresult_error(E_FAIL, L"This build needs " + bytes(download_total_) + L" and this Xbox has " + bytes(free) + L" free.");
            }

            auto builds = co_await Storage::ApplicationData::Current().LocalFolder().CreateFolderAsync(L"builds", Storage::CreationCollisionOption::OpenIfExists);
            auto folder = co_await builds.CreateFolderAsync(version, Storage::CreationCollisionOption::OpenIfExists);
            set_installed(version, false);
            auto running = co_await Transfer::BackgroundDownloader::GetCurrentDownloadsAsync();
            Transfer::BackgroundDownloader downloader;
            auto dispatcher = Window::Current().Dispatcher();

            for (auto const& file : wanted)
            {
                if (download_cancelled_) break;
                download_current_ = 0;
                download_extra_total_ = 0;
                auto existing = co_await folder.TryGetItemAsync(file.name);
                if (existing)
                {
                    auto props = co_await existing.as<Storage::StorageFile>().GetBasicPropertiesAsync();
                    if (file.size > 0 && props.Size() == file.size)
                    {
                        download_done_ += file.size;
                        show_download();
                        continue;
                    }
                    if (file.size == 0 && file.keep_if_present && props.Size() > 0) continue;
                }
                auto target = hstring(std::wstring(folder.Path()) + L"\\" + std::wstring(file.name));
                hstring last_error;
                bool done = false;
                for (auto const& url : file.urls)
                {
                    if (download_cancelled_) break;
                    try
                    {
                        Transfer::DownloadOperation operation{ nullptr };
                        for (auto const& earlier : running)
                        {
                            if (earlier.ResultFile() && earlier.ResultFile().Path() == target && earlier.RequestedUri().AbsoluteUri() == Uri(url).AbsoluteUri())
                            {
                                operation = earlier;
                            }
                        }
                        if (operation)
                        {
                            download_op_ = operation.AttachAsync();
                        }
                        else
                        {
                            auto into = co_await folder.CreateFileAsync(file.name, Storage::CreationCollisionOption::ReplaceExisting);
                            operation = downloader.CreateDownload(Uri(url), into);
                            download_op_ = operation.StartAsync();
                        }
                        download_operation_ = operation;
                        if (download_paused_) operation.Pause();
                        bool sized = file.size > 0;
                        download_op_.Progress([this, dispatcher, sized](auto&&, Transfer::DownloadOperation const& progress_of) {
                            auto progress = progress_of.Progress();
                            auto received = progress.BytesReceived;
                            auto expected = progress.TotalBytesToReceive;
                            dispatcher.RunAsync(Windows::UI::Core::CoreDispatcherPriority::Low, [this, received, expected, sized]() {
                                download_current_ = received;
                                if (!sized) download_extra_total_ = expected;
                                show_download();
                            });
                        });
                        co_await download_op_;
                        download_op_ = nullptr;
                        download_operation_ = nullptr;
                        auto props = co_await (co_await folder.GetFileAsync(file.name)).GetBasicPropertiesAsync();
                        if (file.size > 0 && props.Size() != file.size) throw hresult_error(E_FAIL, file.name + L" arrived incomplete. Retry to resume.");
                        if (props.Size() == 0) throw hresult_error(E_FAIL, file.name + L" arrived empty.");
                        download_done_ += props.Size();
                        if (file.size == 0) download_total_ += props.Size();
                        download_current_ = 0;
                        download_extra_total_ = 0;
                        done = true;
                    }
                    catch (hresult_error const& error)
                    {
                        if (download_cancelled_) throw;
                        // This mirror failed; the next one is tried.
                        last_error = error.message();
                        download_op_ = nullptr;
                        download_operation_ = nullptr;
                    }
                    if (done) break;
                }
                if (!done && !download_cancelled_) throw hresult_error(E_FAIL, last_error.empty() ? hstring(L"No download mirror answered.") : last_error);
                show_download();
            }
            if (!download_cancelled_) set_installed(version, true);
        }
        catch (hresult_error const& error)
        {
            if (!download_cancelled_) failure = error.message();
        }
        download_op_ = nullptr;
        download_operation_ = nullptr;
        downloading_ = {};
        download_paused_ = false;
        if (!failure.empty())
        {
            download_failed_ = version;
            download_reason_ = failure;
            say(L"Download failed: " + failure);
        }
        else if (download_cancelled_)
        {
            say(L"Download cancelled. Download again to continue where it stopped.");
        }
        else
        {
            say((build.playable ? L"Installed " : L"Downloaded ") + build.name + (build.playable ? L". Press Play in My builds." : L"."));
        }
        render_library();
        render_browse();
    }

    void pause_download()
    {
        if (!download_operation_) return;
        try
        {
            download_operation_.Pause();
        }
        catch (...)
        {
        }
        download_paused_ = true;
        render_browse();
    }

    void resume_download()
    {
        download_paused_ = false;
        if (download_operation_)
        {
            try
            {
                download_operation_.Resume();
            }
            catch (...)
            {
            }
        }
        render_browse();
    }

    void cancel_download()
    {
        download_cancelled_ = true;
        if (download_op_) download_op_.Cancel();
    }

    /// Adds the Xbox builds the website publishes (xbox-builds.json, in the package) to Browse.
    fire_and_forget load_catalog()
    {
        auto self = get_strong();
        hstring problem;
        try
        {
            auto file = co_await Storage::StorageFile::GetFileFromApplicationUriAsync(Uri(L"ms-appx:///xbox-builds.json"));
            auto json = co_await Storage::FileIO::ReadTextAsync(file);
            Json::JsonArray list{ nullptr };
            if (!Json::JsonArray::TryParse(json, list)) throw hresult_error(E_FAIL, L"the file is not a list");
            std::vector<std::wstring> seen;
            for (auto const& value : list)
            {
                auto entry = obj(value);
                if (!entry) continue;
                auto game_name = str(entry, L"game");
                if (game_name != L"Fortnite" && game_name != L"Roblox") continue;
                Build b;
                b.game = (game_name == L"Roblox") ? Roblox : Fortnite;
                auto platform = str(entry, L"platform");
                b.name = str(entry, L"name");
                b.group = str(entry, L"season").empty() ? hstring(L"Unknown season") : str(entry, L"season");
                b.date = str(entry, L"date");
                b.detail = generation_name(platform);
                for (auto const& mirror : arr(entry, L"mirrors"))
                {
                    if (mirror.ValueType() == Json::JsonValueType::String && !mirror.GetString().empty()) b.mirrors.push_back(mirror.GetString());
                }
                if (b.name.empty() || b.mirrors.empty()) continue;
                // One folder per build; a build two archives list twice gets a second folder.
                std::wstring key = (b.game == Roblox ? L"roblox-" : L"xbox-") + safe_part(platform) + L"-" + safe_part(b.name);
                auto base = key;
                for (int n = 2; std::find(seen.begin(), seen.end(), key) != seen.end(); ++n) key = base + L"-" + std::to_wstring(n);
                seen.push_back(key);
                b.key = key;
                b.label = b.group + L" · " + b.name;
                builds_.push_back(std::move(b));
            }
        }
        catch (hresult_error const& error)
        {
            problem = error.message();
        }
        say(problem.empty() ? L"Catalogue loaded: " + count_noun(static_cast<uint32_t>(builds_.size()), L"build") : L"The Xbox build list could not be read: " + problem);
        if (page_ == Browse) render_browse();
        if (page_ == MyBuilds) render_library();
    }

    // ------------------------------------------------------------------ settings

    void save_settings()
    {
        if (!sensitivity_ || !view_distance_ || !bots_ || !difficulty_) return;
        auto values = Storage::ApplicationData::Current().LocalSettings().Values();
        values.Insert(L"sensitivity", box_value(sensitivity_.Value()));
        values.Insert(L"invert_y", box_value(invert_y_ ? 1.0 : 0.0));
        values.Insert(L"view_distance", box_value(view_distance_.Value()));
        values.Insert(L"bots", box_value(bots_.Value()));
        values.Insert(L"bot_difficulty", box_value(difficulty_.Value()));
        values.Insert(L"bots_on", box_value(bots_on_ ? 1.0 : 0.0));
        values.Insert(L"after_play", box_value(after_play_));
    }

    /// The bot settings the account keeps (/api/v1/me/gameplay): fetched, or sent, as the Windows
    /// launcher's Load website settings and Sync local settings to website do.
    fire_and_forget sync_bots(bool upload)
    {
        auto self = get_strong();
        if (bots_syncing_) co_return;
        if (!signed_in())
        {
            say(L"Saved on this Xbox. Sign in to sync with website settings.");
            co_return;
        }
        bots_syncing_ = true;
        bots_account_ = user_;
        for (auto& b : bot_sync_buttons_) b.IsEnabled(false);
        say(L"Syncing bot settings...");
        Json::JsonObject body{ nullptr };
        if (upload)
        {
            body = Json::JsonObject();
            body.SetNamedValue(L"bots", Json::JsonValue::CreateBooleanValue(bots_on_));
            body.SetNamedValue(L"bot_count", Json::JsonValue::CreateNumberValue(static_cast<int>(bots_.Value())));
            body.SetNamedValue(L"bot_difficulty", Json::JsonValue::CreateStringValue(difficulties[std::clamp(static_cast<int>(difficulty_.Value()), 0, 4)].word));
        }
        auto answer = co_await authed(upload ? L"PATCH" : L"GET", L"/api/v1/me/gameplay", body);
        bots_syncing_ = false;
        for (auto& b : bot_sync_buttons_) b.IsEnabled(true);
        if (status_of(answer) != 200)
        {
            say(L"Local settings kept. Account sync failed: " + problem_of(answer));
            co_return;
        }
        auto count = static_cast<int>(num(answer, L"bot_count"));
        auto word = str(answer, L"bot_difficulty");
        int level = -1;
        for (int i = 0; i < 5; ++i)
        {
            if (word == difficulties[i].word) level = i;
        }
        if (count < 1 || count > 99 || level < 0)
        {
            say(L"Local settings kept. The account server returned settings this version cannot use.");
            co_return;
        }
        applying_ = true;
        bots_.Value(count);
        difficulty_.Value(level);
        applying_ = false;
        save_settings();
        say(L"Bot settings synced with your account and saved on this Xbox.");
    }

    std::string settings_json(hstring const& version) const
    {
        Json::JsonObject settings;
        settings.SetNamedValue(L"sensitivity", Json::JsonValue::CreateNumberValue(sensitivity_.Value()));
        settings.SetNamedValue(L"invert_y", Json::JsonValue::CreateBooleanValue(invert_y_));
        settings.SetNamedValue(L"view_distance", Json::JsonValue::CreateNumberValue(view_distance_.Value() * 100.0));
        settings.SetNamedValue(L"name", Json::JsonValue::CreateStringValue(signed_in() ? user_ : hstring(L"Player")));
        if (version == L"1.8.1" || version == L"28.01")
            settings.SetNamedValue(L"content_build", Json::JsonValue::CreateStringValue(version));
        return utf8(settings.Stringify());
    }

    // ------------------------------------------------------------------ playing

    fire_and_forget play_build(hstring version)
    {
        auto self = get_strong();
        if (playing_) co_return;
        if (!engine_.load())
        {
            say(L"This package is missing Retrora's engine (retrora_engine.dll). Reinstall Retrora for Xbox.");
            co_return;
        }
        // Taken before any wait: off the UI thread there is no current window.
        auto dispatcher = Window::Current().Dispatcher();
        auto builds = co_await Storage::ApplicationData::Current().LocalFolder().CreateFolderAsync(L"builds", Storage::CreationCollisionOption::OpenIfExists);
        auto folder = co_await builds.CreateFolderAsync(version, Storage::CreationCollisionOption::OpenIfExists);
        co_await resume_foreground(dispatcher);

        auto found = find_build(version);
        bool is_roblox = found && found->game == Roblox;
        say(L"Starting " + version);
        shell_.Visibility(Visibility::Collapsed);
        game_.Visibility(Visibility::Visible);
        loading_.Visibility(Visibility::Visible);
        loading_text_.Text((is_roblox ? L"Loading Roblox " : L"Loading Fortnite ") + version);
        game_error_.Text(L"");
        lobby_.Visibility(Visibility::Collapsed);
        hud_.Visibility(Visibility::Collapsed);
        pause_.Visibility(Visibility::Collapsed);
        ended_.Visibility(Visibility::Collapsed);
        // Lets the panel get its size before the engine builds a swap chain for it.
        co_await resume_after(std::chrono::milliseconds(50));
        co_await resume_foreground(dispatcher);

        char error[1024]{};
        // wgpu draws into the panel through its native interface.
        auto native = panel_.as<ISwapChainPanelNative>();
        auto dir = utf8(folder.Path());
        auto settings = settings_json(version);
        auto code = engine_.start(native.get(), pixel(panel_.ActualWidth()), pixel(panel_.ActualHeight()), dir.c_str(), settings.c_str(), error, sizeof error);
        if (code != 0)
        {
            game_error_.Text(L"The game could not start: " + wide(error));
            loading_.Visibility(Visibility::Collapsed);
            lobby_.Visibility(Visibility::Visible);
            lobby_play_.IsEnabled(false);
            co_return;
        }
        lobby_play_.IsEnabled(true);
        playing_ = true;
        playing_roblox_ = is_roblox;
        in_match_ = false;
        paused_ = false;
        frame_count_ = 0;
        last_tick_ = 0;
        rendering_ = Media::CompositionTarget::Rendering([this](auto&&, auto&&) { tick(); });
    }

    /// One frame: the controller's state goes to the engine, the engine steps and draws, and every
    /// few frames the overlay reads the engine's state.
    void tick()
    {
        if (!playing_) return;
        LARGE_INTEGER now{}, rate{};
        QueryPerformanceCounter(&now);
        QueryPerformanceFrequency(&rate);
        double dt = last_tick_ ? double(now.QuadPart - last_tick_) / double(rate.QuadPart) : 0.0;
        last_tick_ = now.QuadPart;

        // The standard gamepad layout the engine's pad code reads.
        float axes[4]{};
        float buttons[17]{};
        auto pads = Windows::Gaming::Input::Gamepad::Gamepads();
        bool menu = false;
        if (pads.Size() > 0)
        {
            using Windows::Gaming::Input::GamepadButtons;
            auto reading = pads.GetAt(0).GetCurrentReading();
            axes[0] = static_cast<float>(reading.LeftThumbstickX);
            axes[1] = static_cast<float>(-reading.LeftThumbstickY);
            axes[2] = static_cast<float>(reading.RightThumbstickX);
            axes[3] = static_cast<float>(-reading.RightThumbstickY);
            auto held = [&](GamepadButtons b) { return (reading.Buttons & b) == b ? 1.0f : 0.0f; };
            buttons[0] = held(GamepadButtons::A);
            buttons[1] = held(GamepadButtons::B);
            buttons[2] = held(GamepadButtons::X);
            buttons[3] = held(GamepadButtons::Y);
            buttons[4] = held(GamepadButtons::LeftShoulder);
            buttons[5] = held(GamepadButtons::RightShoulder);
            buttons[6] = static_cast<float>(reading.LeftTrigger);
            buttons[7] = static_cast<float>(reading.RightTrigger);
            buttons[8] = held(GamepadButtons::View);
            buttons[9] = held(GamepadButtons::Menu);
            buttons[10] = held(GamepadButtons::LeftThumbstick);
            buttons[11] = held(GamepadButtons::RightThumbstick);
            buttons[12] = held(GamepadButtons::DPadUp);
            buttons[13] = held(GamepadButtons::DPadDown);
            buttons[14] = held(GamepadButtons::DPadLeft);
            buttons[15] = held(GamepadButtons::DPadRight);
            menu = buttons[9] > 0.5f;
        }
        if (!playing_roblox_)
        {
            if (menu && !menu_held_ && in_match_) set_paused(!paused_);
            menu_held_ = menu;
            if (paused_ || !in_match_)
            {
                // Menus own the controller; the game sees nothing pressed.
                std::fill(std::begin(axes), std::end(axes), 0.0f);
                std::fill(std::begin(buttons), std::end(buttons), 0.0f);
            }
        }
        else if (buttons[8] > 0.5f)
        {
            // View button returns to the Retrora Xbox launcher from Roblox Xbox Edition.
            stop_game();
            return;
        }

        auto state = engine_.frame(dt, axes, buttons);
        ++frame_count_;
        if (state < 0)
        {
            auto why = engine_.ask("error");
            stop_game();
            say(L"The game stopped: " + wide(why));
            return;
        }
        drain_audio();
        if (loading_.Visibility() == Visibility::Visible)
        {
            auto progress = wide(engine_.ask("loading"));
            if (state >= 1)
            {
                loading_.Visibility(Visibility::Collapsed);
                if (!in_match_ && !playing_roblox_)
                {
                    lobby_.Visibility(Visibility::Visible);
                    lobby_play_.Focus(FocusState::Programmatic);
                }
            }
            else if (!progress.empty())
            {
                loading_text_.Text(progress);
            }
        }
        if (!playing_roblox_)
        {
            if (joining_ && frame_count_ % 6 == 0) watch_join();
            if (in_match_ && frame_count_ % 6 == 0) show_hud();
        }
    }

    void show_hud()
    {
        Json::JsonObject hud{ nullptr };
        if (!Json::JsonObject::TryParse(wide(engine_.ask("hud")), hud)) return;
        hud_health_.Text(L"HEALTH  " + to_hstring(static_cast<int>(num(hud, L"health"))));
        hud_shield_.Text(L"SHIELD  " + to_hstring(static_cast<int>(num(hud, L"shield"))));
        auto weapon = str(hud, L"weapon");
        auto loaded = field(hud, L"loaded");
        hstring ammo;
        if (loaded && loaded.ValueType() == Json::JsonValueType::Number)
        {
            ammo = L"   " + to_hstring(static_cast<int>(loaded.GetNumber()));
            auto reserve = field(hud, L"reserve");
            if (reserve && reserve.ValueType() == Json::JsonValueType::Number) ammo = ammo + L" / " + to_hstring(static_cast<int>(reserve.GetNumber()));
        }
        hud_weapon_.Text(weapon + ammo);
        hud_left_.Text(to_hstring(static_cast<int>(num(hud, L"players_left"))) + L" LEFT   " + to_hstring(static_cast<int>(num(hud, L"kills"))) + L" ELIMINATIONS");
        auto storm = obj(field(hud, L"storm"));
        if (storm)
        {
            auto seconds = static_cast<int>(num(storm, L"ends_in"));
            wchar_t clock[16]{};
            swprintf_s(clock, L"%d:%02d", seconds / 60, seconds % 60);
            hud_storm_.Text((flag(storm, L"shrinking") ? hstring(L"STORM SHRINKING  ") : hstring(L"STORM EYE SHRINKS IN  ")) + clock);
        }
        else
        {
            hud_storm_.Text(L"");
        }
        auto prompt = field(hud, L"prompt");
        hstring line = prompt && prompt.ValueType() == Json::JsonValueType::String ? prompt.GetString() : hstring{};
        // Online, the match waits for its warmup to end before the bus leaves.
        auto waiting = field(hud, L"waiting");
        if (line.empty() && waiting && waiting.ValueType() == Json::JsonValueType::Number && waiting.GetNumber() > 0)
        {
            line = L"The bus leaves in " + to_hstring(static_cast<int>(waiting.GetNumber() + 0.99)) + L"s";
        }
        hud_prompt_.Text(line);
        auto ended = obj(field(hud, L"ended"));
        if (ended && ended_.Visibility() != Visibility::Visible)
        {
            ended_text_.Text(flag(ended, L"won") ? hstring(L"#1 VICTORY ROYALE") : L"#" + to_hstring(static_cast<int>(num(ended, L"place"))) + L"  ELIMINATED");
            ended_.Visibility(Visibility::Visible);
            ended_back_.Focus(FocusState::Programmatic);
        }
    }

    /// A solo match against bots, run entirely in the engine. `why` says why it is not online.
    void start_match(hstring const& why = {})
    {
        Json::JsonObject command;
        command.SetNamedValue(L"cmd", Json::JsonValue::CreateStringValue(L"solo"));
        command.SetNamedValue(L"bots", Json::JsonValue::CreateNumberValue(bots_on_ ? bots_.Value() : 0.0));
        command.SetNamedValue(L"seed", Json::JsonValue::CreateNumberValue(static_cast<double>(GetTickCount64() % 1000000)));
        auto refused = engine_.run(utf8(command.Stringify()));
        if (!refused.empty())
        {
            game_error_.Text(wide(refused));
            return;
        }
        in_match_ = true;
        online_ = false;
        paused_ = false;
        lobby_.Visibility(Visibility::Collapsed);
        ended_.Visibility(Visibility::Collapsed);
        hud_.Visibility(Visibility::Visible);
        show_friends(false);
        game_error_.Text(why);
        send_presence();
    }

    void leave_match()
    {
        engine_.run(R"({"cmd":"leave"})");
        in_match_ = false;
        online_ = false;
        joining_ = false;
        paused_ = false;
        show_matchmaking(false);
        game_error_.Text(L"");
        hud_.Visibility(Visibility::Collapsed);
        pause_.Visibility(Visibility::Collapsed);
        ended_.Visibility(Visibility::Collapsed);
        lobby_.Visibility(Visibility::Visible);
        lobby_play_.Focus(FocusState::Programmatic);
    }

    void set_paused(bool on)
    {
        if (!in_match_) return;
        paused_ = on;
        engine_.run(on ? R"({"cmd":"pause","on":true})" : R"({"cmd":"pause","on":false})");
        pause_.Visibility(on ? Visibility::Visible : Visibility::Collapsed);
        if (on) pause_resume_.Focus(FocusState::Programmatic);
    }

    winrt::Windows::Media::Playback::MediaPlayer audio_loop_{ nullptr };
    std::vector<winrt::Windows::Media::Playback::MediaPlayer> audio_pool_;
    size_t audio_next_ = 0;

    void drain_audio()
    {
        if (!engine_.query) return;
        auto raw = engine_.ask("audio");
        if (raw.size() <= 2) return;
        winrt::Windows::Data::Json::JsonArray cues{ nullptr };
        if (!winrt::Windows::Data::Json::JsonArray::TryParse(wide(raw), cues) || !cues) return;
        for (uint32_t i = 0; i < cues.Size(); ++i)
        {
            auto val = cues.GetAt(i);
            if (val.ValueType() != winrt::Windows::Data::Json::JsonValueType::String) continue;
            auto cue = std::wstring(val.GetString());
            if (cue == L"loop:stop")
            {
                if (audio_loop_) audio_loop_.Pause();
            }
            else if (cue.rfind(L"loop:", 0) == 0)
            {
                auto name = cue.substr(5);
                try
                {
                    if (!audio_loop_)
                    {
                        audio_loop_ = winrt::Windows::Media::Playback::MediaPlayer();
                        audio_loop_.IsLoopingEnabled(true);
                    }
                    audio_loop_.Volume(name == L"lobby" ? 0.28 : 0.35);
                    audio_loop_.Source(winrt::Windows::Media::Core::MediaSource::CreateFromUri(
                        winrt::Windows::Foundation::Uri(L"ms-appx:///Assets/Audio/" + name + L".m4a")));
                    audio_loop_.Play();
                }
                catch (...) {}
            }
            else
            {
                try
                {
                    if (audio_pool_.size() < 10)
                    {
                        audio_pool_.push_back(winrt::Windows::Media::Playback::MediaPlayer());
                    }
                    auto& p = audio_pool_[audio_next_ % audio_pool_.size()];
                    ++audio_next_;
                    p.Volume((cue == L"footstep" || cue == L"storm") ? 0.22 : 0.45);
                    p.Source(winrt::Windows::Media::Core::MediaSource::CreateFromUri(
                        winrt::Windows::Foundation::Uri(L"ms-appx:///Assets/Audio/" + cue + L".m4a")));
                    p.Play();
                }
                catch (...) {}
            }
        }
    }

    void stop_audio()
    {
        try { if (audio_loop_) { audio_loop_.Pause(); audio_loop_.Source(nullptr); } } catch (...) {}
        for (auto& p : audio_pool_)
        {
            try { p.Pause(); p.Source(nullptr); } catch (...) {}
        }
    }

    void stop_game()
    {
        stop_audio();
        if (rendering_)
        {
            Media::CompositionTarget::Rendering(rendering_);
            rendering_ = {};
        }
        if (playing_ && engine_.stop) engine_.stop();
        playing_ = false;
        joining_ = false;
        online_ = false;
        show_matchmaking(false);
        show_friends(false);
        in_match_ = false;
        paused_ = false;
        game_.Visibility(Visibility::Collapsed);
        shell_.Visibility(Visibility::Visible);
        show_page(MyBuilds);
        say(L"The game closed.");
    }
};

int __stdcall wWinMain(HINSTANCE, HINSTANCE, PWSTR, int)
{
    Application::Start([](auto&&) { make<App>(); });
    return 0;
}
