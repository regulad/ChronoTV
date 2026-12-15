// SPDX-License-Identifier: AGPL-3.0-or-later

//! Declares what ChronoTV calls of libobs and OBS's frontend API, from the
//! headers of the OBS that `buildspec.json` pins.

use std::path::PathBuf;
use std::{env, fs};

/// What `lib.rs` re-exports, and the plugin calls. Their types come with them.
const FUNCTIONS: &str = "\
    blog|bmalloc|bfree|os_gettime_ns\
    |obs_get_version_string|obs_current_module|obs_module_text|obs_module_get_config_path\
    |obs_queue_task|obs_in_task_thread|obs_get_video_info|obs_get_video_frame_time\
    |obs_(add|remove)_tick_callback|obs_register_source_s\
    |obs_source_output_(video|audio)|obs_source_set_async_unbuffered|video_format_get_parameters_for_format\
    |obs_encoder_(get_codec|get_id|get_display_name|video|packet_release)|video_output_get_info\
    |obs_output_((add|remove)_packet_callback|get_name|get_id|release|get_video_encoder2)\
    |obs_source_(create_private|release|update|properties|video_render|get_width|get_height|get_name)\
    |obs_source_(showing|media_restart|media_play_pause|media_stop|media_started)\
    |obs_hotkey_(register_source|pair_register_source|unregister|pair_unregister)|obs_hotkeys_save_source\
    |obs_source_(create|get_ref|get_unversioned_id|get_settings|copy_filters|remove|set_name)|obs_get_source_by_name\
    |obs_source_(get|set)_(volume|balance_value|sync_offset|audio_mixers|flags|monitoring_enabled)\
    |obs_source_(muted|set_muted|push_to_mute_enabled|enable_push_to_mute|push_to_talk_enabled|enable_push_to_talk)\
    |obs_source_(get|set)_push_to_(mute|talk)_delay\
    |obs_enum_(sources|scenes)|obs_(scene|group)_from_source|obs_scene_(enum_items|add)\
    |obs_sceneitem_(get_source|get_info2|set_info2|get_crop|set_crop|visible|set_visible|locked|set_locked)\
    |obs_sceneitem_(get|set)_(order_position|blending_method|blending_mode|scale_filter)\
    |obs_sceneitem_(get|set)_(transition|transition_duration)|obs_sceneitem_(remove|get_scene|addref|release)\
    |obs_data_has_user_value\
    |obs_get_source_(properties|defaults)\
    |obs_data_(create|release|apply|erase|first|get_string|get_default_obj|array_release)\
    |obs_data_(create_from_json_file_safe|save_json_safe)\
    |obs_data_set_(bool|string|int)|obs_data_get_(int|bool)|obs_data_set_default_(string|double|int|bool|obj|array)\
    |obs_data_item_(next|get_name|has_default_value|gettype|numtype)\
    |obs_data_item_get_default_(string|double|int|bool|obj|array)\
    |obs_properties_(create|add_text|add_int|add_bool|add_list|remove_by_name|add_group)\
    |obs_property_set_long_description|obs_property_list_add_int\
    |obs_frontend_(get_(streaming|recording|replay_buffer)_output|(add|remove)_event_callback|get_main_window_handle)\
    |obs_frontend_add_tools_menu_item|obs_frontend_get_(profile_config|current_profile)\
    |config_(get_int|set_int|save_safe)";

/// Constants that no function's types bring with them.
const CONSTANTS: &str = "LOG_(ERROR|WARNING|INFO|DEBUG)\
    |OBS_SOURCE_(VIDEO|AUDIO|ASYNC_VIDEO|CUSTOM_DRAW|SRGB|CONTROLLABLE_MEDIA)\
    |OBS_SOURCE_FRAME_LINEAR_ALPHA|MAX_OUTPUT_VIDEO_ENCODERS|MAX_AV_PLANES|CONFIG_SUCCESS";

/// Enums whose values no function's types bring with them: a frame's
/// transfer is a byte (`obs_source_frame`'s `trc`), which holds one of these.
const TYPES: &str = "video_trc";

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));

    // CMake names a file that lists the include directories of its OBS
    // targets, one a line (CMakeLists.txt). Without it, as for cargo by hand,
    // they're where the windows-x64 preset's configure installs OBS's
    // headers.
    println!("cargo::rerun-if-env-changed=CHRONOTV_OBS_INCLUDE");
    let includes: Vec<PathBuf> = match env::var_os("CHRONOTV_OBS_INCLUDE") {
        Some(list) => {
            println!("cargo::rerun-if-changed={}", PathBuf::from(&list).display());
            fs::read_to_string(&list)
                .expect("the list of OBS's include directories")
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(PathBuf::from)
                .collect()
        }
        // In the folder of its own that the bootstrap installs x64's OBS in
        // (cmake/common/buildspec_common.cmake).
        None => vec![manifest.join("../../.deps/obs-studio-install-x64/include")],
    };
    let found = includes.iter().any(|include| include.join("obs-module.h").exists());
    assert!(found, "OBS's headers are missing from {includes:?}: configure with CMake first (AGENTS.md, \"Building\")");
    // Another OBS has another obsconfig.h. Only where there is one: cargo
    // takes a missing file for one that changed, and would run this, and
    // build everything after it, every time.
    for config in includes.iter().map(|include| include.join("obsconfig.h")).filter(|config| config.exists()) {
        println!("cargo::rerun-if-changed={}", config.display());
    }

    // On ARM64, libobs's util/sse-intrin.h takes SSE from simde, whose
    // simde_mm_sfence, under clang for MSVC's ABI (no __GNUC__, C11), calls
    // C11's atomic_thread_fence(memory_order_seq_cst) without including
    // <stdatomic.h>, as MSVC itself never reaches (simde/x86/sse.h, obs-deps
    // 2026-10-23). Clang's own <stdatomic.h> declares both for C there.
    let windows_arm64 = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("aarch64");
    let atomics = if windows_arm64 { "#include <stdatomic.h>\n" } else { "" };
    bindgen::Builder::default()
        .header_contents(
            "chronotv-obs.h",
            &format!("{atomics}#include <obs-module.h>\n#include <obs-frontend-api.h>\n#include <util/config-file.h>\n#include <util/platform.h>\n"),
        )
        .clang_args(includes.iter().map(|include| format!("-I{}", include.display())))
        // libobs's util/util_uint64.h calls MSVC's _udiv128 without a
        // declaration that clang sees, which clang makes an error.
        .clang_arg("-Wno-error=implicit-function-declaration")
        .allowlist_function(FUNCTIONS)
        .allowlist_var(CONSTANTS)
        .allowlist_type(TYPES)
        // An enum's values as constants, under the names the headers give
        // them.
        .default_enum_style(bindgen::EnumVariation::Consts)
        .prepend_enum_name(false)
        // A source's callbacks start out null.
        .derive_default(true)
        .layout_tests(false)
        .generate()
        .expect("OBS's declarations")
        .write_to_file(out.join("obs.rs"))
        .expect("writing obs.rs");
}
