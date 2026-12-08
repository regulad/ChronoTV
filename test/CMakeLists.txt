add_executable(chronotv-unit unit.c)
target_link_libraries(chronotv-unit PRIVATE chronotv-bitstream chronotv-clock-format chronotv-timesync)
add_test(NAME unit COMMAND chronotv-unit)

# Reads this computer's clock settings, as the plugin does; passes when every
# reading succeeds, whatever the verdict.
add_executable(chronotv-timesync-probe timesync-probe.c)
target_link_libraries(chronotv-timesync-probe PRIVATE chronotv-timesync)
add_test(NAME timesync-read COMMAND chronotv-timesync-probe)

# The diagnostics through sentry-native, with a transport of the test's: no
# network.
add_executable(chronotv-diagnostics-test diagnostics.c)
target_link_libraries(chronotv-diagnostics-test PRIVATE chronotv-diagnostics shell32)
add_test(NAME diagnostics COMMAND chronotv-diagnostics-test "${CMAKE_CURRENT_BINARY_DIR}/diagnostics-database")

add_executable(chronotv-stamp-file stamp-file.c)
target_link_libraries(chronotv-stamp-file PRIVATE chronotv-bitstream)

# Needs PowerShell 7 and FFmpeg with libx264 and libx265; skipped without
# FFmpeg.
add_test(
  NAME ffmpeg
  COMMAND
    pwsh -NoProfile -File "${CMAKE_CURRENT_SOURCE_DIR}/check-ffmpeg.ps1" -StampFile "$<TARGET_FILE:chronotv-stamp-file>"
    -WorkDir "${CMAKE_CURRENT_BINARY_DIR}/ffmpeg"
)
set_tests_properties(ffmpeg PROPERTIES SKIP_RETURN_CODE 77)
