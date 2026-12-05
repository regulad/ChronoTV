add_executable(openclockinject-unit unit.c)
target_link_libraries(openclockinject-unit PRIVATE openclockinject-bitstream openclockinject-timesync)
add_test(NAME unit COMMAND openclockinject-unit)

# Reads this computer's clock settings, as the plugin does; passes when every
# reading succeeds, whatever the verdict.
add_executable(openclockinject-timesync-probe timesync-probe.c)
target_link_libraries(openclockinject-timesync-probe PRIVATE openclockinject-timesync)
add_test(NAME timesync-read COMMAND openclockinject-timesync-probe)

# The diagnostics through sentry-native, with a transport of the test's: no
# network.
add_executable(openclockinject-diagnostics-test diagnostics.c)
target_link_libraries(openclockinject-diagnostics-test PRIVATE openclockinject-diagnostics shell32)
add_test(NAME diagnostics COMMAND openclockinject-diagnostics-test "${CMAKE_CURRENT_BINARY_DIR}/diagnostics-database")

add_executable(openclockinject-stamp-file stamp-file.c)
target_link_libraries(openclockinject-stamp-file PRIVATE openclockinject-bitstream)

# Needs PowerShell 7 and FFmpeg with libx264 and libx265; skipped without
# FFmpeg.
add_test(
  NAME ffmpeg
  COMMAND
    pwsh -NoProfile -File "${CMAKE_CURRENT_SOURCE_DIR}/check-ffmpeg.ps1" -StampFile
    "$<TARGET_FILE:openclockinject-stamp-file>" -WorkDir "${CMAKE_CURRENT_BINARY_DIR}/ffmpeg"
)
set_tests_properties(ffmpeg PROPERTIES SKIP_RETURN_CODE 77)
