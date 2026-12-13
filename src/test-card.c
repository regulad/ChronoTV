// SPDX-License-Identifier: AGPL-3.0-or-later

/* The test publisher's test card, a module of its own, which only the test
 * publisher's image builds (CHRONOTV_TEST_CARD, CMakeLists.txt). As module.c
 * is the plugin's, this is the module that libobs loads, since libobs's macros
 * for declaring one are C's; the card itself is Rust
 * (crates/chronotv-test-card), which CMake links in beside this file. */

#include <obs-module.h>
#include <plugin-support.h>

OBS_DECLARE_MODULE()
OBS_MODULE_USE_DEFAULT_LOCALE(PLUGIN_NAME, "en-US")

/* crates/chronotv-test-card/src/lib.rs */
bool chronotv_test_card_load(void);
void chronotv_test_card_unload(void);

bool obs_module_load(void)
{
	return chronotv_test_card_load();
}

void obs_module_unload(void)
{
	chronotv_test_card_unload();
}
