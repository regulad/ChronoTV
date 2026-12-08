// SPDX-License-Identifier: AGPL-3.0-or-later

/* The clock source, ChronoTV Clock (AGENTS.md, "The clock source"). */

#pragma once

#ifdef __cplusplus
extern "C" {
#endif

/* Registers the source with libobs, as the module loads. */
void chronotv_clock_source_register(void);

#ifdef __cplusplus
}
#endif
