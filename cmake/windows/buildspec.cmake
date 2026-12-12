# CMake Windows build dependencies module

include_guard(GLOBAL)

include(buildspec_common)

# _check_dependencies_windows: Set up Windows slice for _check_dependencies
function(_check_dependencies_windows)
  set(arch ${CMAKE_VS_PLATFORM_NAME})
  set(platform windows-${arch})

  set(dependencies_dir "${CMAKE_CURRENT_SOURCE_DIR}/.deps")
  set(prebuilt_filename "windows-deps-VERSION-ARCH-REVISION.zip")
  set(prebuilt_destination "obs-deps-VERSION-ARCH")
  set(qt6_filename "windows-deps-qt6-VERSION-ARCH-REVISION.zip")
  set(qt6_destination "obs-deps-qt6-VERSION-ARCH")
  set(obs-studio_filename "VERSION.zip")
  set(obs-studio_destination "obs-studio-VERSION")
  set(dependencies_list prebuilt qt6 obs-studio)

  _chronotv_qt_host_tools()
  _check_dependencies()
endfunction()

# ChronoTV: Qt's host tools, for a build for another architecture than the
# computer's, as OBS's own cmake/windows/buildspec.cmake handles it
# (_handle_qt_cross_compile): an x64 computer building for ARM64 runs x64's
# moc, uic and rcc, from the x64 Qt that QT_HOST_PATH names. OBS's configure,
# which the bootstrap runs, requires it too, so _setup_obs_studio passes it
# on. The host's Qt comes from buildspec.json's entry for it, checked by its
# hash, and goes into .deps beside the target's, outside CMAKE_PREFIX_PATH.
function(_chronotv_qt_host_tools)
  string(TOLOWER "${CMAKE_VS_PLATFORM_NAME}" target_arch)
  string(TOLOWER "${CMAKE_HOST_SYSTEM_PROCESSOR}" host_arch)
  string(REPLACE "amd64" "x64" host_arch "${host_arch}")
  if(host_arch STREQUAL target_arch)
    unset(QT_HOST_PATH CACHE)
    unset(QT_REQUIRE_HOST_PATH_CHECK CACHE)
    return()
  endif()

  file(READ "${CMAKE_CURRENT_SOURCE_DIR}/buildspec.json" buildspec)
  string(JSON qt6 GET ${buildspec} dependencies qt6)
  string(JSON version GET ${qt6} version)
  string(JSON url GET ${qt6} baseUrl)
  string(JSON hash GET ${qt6} hashes windows-${host_arch})

  set(dependencies_dir "${CMAKE_CURRENT_SOURCE_DIR}/.deps")
  set(file "windows-deps-qt6-${version}-${host_arch}.zip")
  set(destination "${dependencies_dir}/obs-deps-qt6-${version}-${host_arch}")
  set(stamp "${dependencies_dir}/.dependency_qt6_${host_arch}.sha256")
  if(EXISTS "${stamp}")
    file(READ "${stamp}" installed)
  endif()

  message(STATUS "Setting up Qt's host tools (${host_arch}, for ${target_arch})")
  if(NOT installed STREQUAL hash OR NOT EXISTS "${destination}/bin")
    if(NOT EXISTS "${dependencies_dir}/${file}")
      file(
        DOWNLOAD "${url}/${version}/${file}" "${dependencies_dir}/${file}"
        STATUS download_status
        EXPECTED_HASH SHA256=${hash}
      )
      list(GET download_status 0 error_code)
      if(error_code GREATER 0)
        list(GET download_status 1 error_message)
        file(REMOVE "${dependencies_dir}/${file}")
        message(FATAL_ERROR "Unable to download ${url}/${version}/${file}: ${error_message}")
      endif()
    endif()
    file(REMOVE_RECURSE "${destination}")
    file(MAKE_DIRECTORY "${destination}")
    file(ARCHIVE_EXTRACT INPUT "${dependencies_dir}/${file}" DESTINATION "${destination}")
    file(WRITE "${stamp}" "${hash}")
  endif()
  set(QT_HOST_PATH "${destination}" CACHE PATH "Qt's host tools, for building for another architecture" FORCE)
  # OBS's ARM64 Qt is built on ARM64, not cross-compiled, so Qt takes its
  # tools from QT_HOST_PATH only when asked to check for it, as OBS's own
  # bootstrap asks: without it, AUTOMOC ran ARM64's moc.exe on x64.
  set(QT_REQUIRE_HOST_PATH_CHECK TRUE CACHE STRING "Qt's host tools are required" FORCE)
  message(STATUS "Setting up Qt's host tools (${host_arch}, for ${target_arch}) - done")
endfunction()

_check_dependencies_windows()
