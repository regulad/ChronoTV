// SPDX-License-Identifier: AGPL-3.0-or-later

/* The module that libobs loads. libobs's macros for declaring one are C's
 * (obs-module.h), so they stay here, with the two entry points they go with:
 * the plugin itself is Rust (crates/chronotv-plugin), which CMake links in
 * beside this file. Its bodies run under the diagnostics' crash filter there
 * (AGENTS.md, "Diagnostics"). */

#include <obs-module.h>
#include <plugin-support.h>

OBS_DECLARE_MODULE()
OBS_MODULE_USE_DEFAULT_LOCALE(PLUGIN_NAME, "en-US")

/* crates/chronotv-plugin/src/lib.rs */
bool chronotv_plugin_load(void);
void chronotv_plugin_unload(void);

bool obs_module_load(void)
{
	return chronotv_plugin_load();
}

void obs_module_unload(void)
{
	chronotv_plugin_unload();
}
