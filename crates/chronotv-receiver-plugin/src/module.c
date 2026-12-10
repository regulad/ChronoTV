// SPDX-License-Identifier: AGPL-3.0-or-later

/* The receiver's module, which libobs loads: chronotv-receiver.dll, an
 * experiment (AGENTS.md, "Receiving"). libobs's macros for declaring a module
 * are C's (obs-module.h), so they're here, as the plugin's are in
 * src/module.c; the module itself is Rust (lib.rs), which CMake links in
 * beside this file. */

#include <obs-module.h>
#include <plugin-support.h>

OBS_DECLARE_MODULE()
OBS_MODULE_USE_DEFAULT_LOCALE(PLUGIN_NAME, "en-US")

/* lib.rs */
bool chronotv_receiver_load(void);

bool obs_module_load(void)
{
	return chronotv_receiver_load();
}
