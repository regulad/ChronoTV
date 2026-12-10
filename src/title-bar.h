// SPDX-License-Identifier: AGPL-3.0-or-later

#pragma once

#ifdef __cplusplus
extern "C" {
#endif

/* Puts "ChronoTV <version>" in OBS's title bar, after OBS's own version, and
 * puts it back each time OBS sets its title (AGENTS.md, "Versioning"). The
 * version is UTF-8. Called on the UI thread, once OBS has loaded. */
void chronotv_title_bar_start(const char *version);

/* Stops putting it back, as OBS exits or the plugin unloads, and does nothing
 * after the first time. Called on the UI thread. */
void chronotv_title_bar_stop(void);

#ifdef __cplusplus
}
#endif
