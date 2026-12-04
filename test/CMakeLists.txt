add_executable(openclockinject-unit unit.c)
target_link_libraries(openclockinject-unit PRIVATE openclockinject-bitstream)
add_test(NAME unit COMMAND openclockinject-unit)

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
