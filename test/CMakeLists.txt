# The tests are cargo's, in the crates (crates/, installer/). CTest runs them,
# so that one command runs every test there is.
#
# Cargo runs here as it does by hand, from the repository's root and into its
# target/, so that both share one build. Its build scripts then take OBS's
# headers and sentry-native from where the windows-x64 presets leave them
# (crates/chronotv-obs-sys/build.rs, crates/chronotv-diagnostics/build.rs),
# which is why this build comes first.
set(_chronotv_cargo "$<TARGET_FILE:Rust::Cargo>")
set(_chronotv_cargo_tests "")

add_test(NAME cargo COMMAND "${_chronotv_cargo}" test --workspace --locked WORKING_DIRECTORY "${PROJECT_SOURCE_DIR}")
list(APPEND _chronotv_cargo_tests cargo)

# Reads this computer's clock settings, as the plugin does; passes when every
# reading succeeds, whatever the verdict.
add_test(
  NAME timesync-read
  COMMAND "${_chronotv_cargo}" run --locked --package chronotv-timesync --example chronotv-timesync-probe
  WORKING_DIRECTORY "${PROJECT_SOURCE_DIR}"
)
list(APPEND _chronotv_cargo_tests timesync-read)

# Stamps a file as the plugin stamps OBS's packets, for the check below.
add_test(
  NAME stamp-file
  COMMAND "${_chronotv_cargo}" build --locked --package chronotv-core --example chronotv-stamp-file
  WORKING_DIRECTORY "${PROJECT_SOURCE_DIR}"
)
set_tests_properties(stamp-file PROPERTIES FIXTURES_SETUP stamp-file)
list(APPEND _chronotv_cargo_tests stamp-file)

# Receives a stream without OBS, for the check below.
add_test(
  NAME receive-probe
  COMMAND "${_chronotv_cargo}" build --locked --package chronotv-receive --example chronotv-receive-probe
  WORKING_DIRECTORY "${PROJECT_SOURCE_DIR}"
)
set_tests_properties(receive-probe PROPERTIES FIXTURES_SETUP receive-probe)
list(APPEND _chronotv_cargo_tests receive-probe)

# One cargo at a time: each waits for the others' lock on target/ anyway.
#
# Each compiles with the rustc that Corrosion found, as CMake's build does
# (CARGO_BUILD_RUSTC in Corrosion.cmake). Rust::Cargo is the toolchain's own
# cargo.exe, which otherwise calls rustup's rustc proxy from PATH, in each
# crates.io package's own folder, where the package's rust-toolchain.toml
# steers the proxy: proc-macro2's and quote's ask for rust-src, which rustup
# then installed for two build scripts at once on GitHub's runner, and the
# second failed on the first's files (Check, 2026-12-09).
set_tests_properties(
  ${_chronotv_cargo_tests}
  PROPERTIES RESOURCE_LOCK cargo ENVIRONMENT_MODIFICATION "CARGO_BUILD_RUSTC=set:$<TARGET_FILE:Rust::Rustc>"
)

# The receiver's tests load FFmpeg's DLLs, which are obs-deps' (CMakeLists.txt).
set_property(TEST cargo APPEND PROPERTY ENVIRONMENT_MODIFICATION "PATH=path_list_prepend:${_chronotv_ffmpeg_dir}/bin")

# Needs PowerShell 7 and FFmpeg with libx264 and libx265; skipped without
# FFmpeg.
add_test(
  NAME ffmpeg
  COMMAND
    pwsh -NoProfile -File "${CMAKE_CURRENT_SOURCE_DIR}/check-ffmpeg.ps1" -StampFile
    "${PROJECT_SOURCE_DIR}/target/debug/examples/chronotv-stamp-file.exe" -WorkDir "${CMAKE_CURRENT_BINARY_DIR}/ffmpeg"
)
set_tests_properties(ffmpeg PROPERTIES FIXTURES_REQUIRED stamp-file SKIP_RETURN_CODE 77)

# The receiver against a live stream, which FFmpeg sends it over SRT, without
# OBS. Needs PowerShell 7 and FFmpeg with libx264 and SRT; skipped without
# FFmpeg.
add_test(
  NAME receive
  COMMAND
    pwsh -NoProfile -File "${CMAKE_CURRENT_SOURCE_DIR}/check-receive.ps1" -StampFile
    "${PROJECT_SOURCE_DIR}/target/debug/examples/chronotv-stamp-file.exe" -Probe
    "${PROJECT_SOURCE_DIR}/target/debug/examples/chronotv-receive-probe.exe" -FFmpegBin "${_chronotv_ffmpeg_dir}/bin"
    -WorkDir "${CMAKE_CURRENT_BINARY_DIR}/receive"
)
set_tests_properties(receive PROPERTIES FIXTURES_REQUIRED "stamp-file;receive-probe" SKIP_RETURN_CODE 77)
