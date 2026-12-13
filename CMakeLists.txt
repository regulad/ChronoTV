cmake_minimum_required(VERSION 3.28...3.30)

include("${CMAKE_CURRENT_SOURCE_DIR}/cmake/common/bootstrap.cmake" NO_POLICY_SCOPE)

# ChronoTV's version, buildspec.json's (AGENTS.md, "Versioning"):
# HOST.YYYY.M.D, or HOST.YYYY.M.D_N for a later release of the day, which
# project() refuses. project() gets the four numbers of the DLL's version
# resource, HOST.YYYY.MMDD.N, as 33.2026.1210.1 for 33.2026.12.10_1, which
# rise with every release, so that Windows Installer replaces the DLL. The
# version as it's written is PLUGIN_VERSION (bootstrap.cmake).
if(NOT _version MATCHES "^([0-9]+)\\.([0-9]+)\\.([0-9]+)\\.([0-9]+)(_([1-9]))?$")
  message(FATAL_ERROR "buildspec.json's version, ${_version}, isn't HOST.YYYY.M.D or HOST.YYYY.M.D_N (N from 1 to 9)")
endif()
set(_version_numbers "${CMAKE_MATCH_1}.${CMAKE_MATCH_2}")
set(_version_later "${CMAKE_MATCH_6}")
math(EXPR _version_month_day "${CMAKE_MATCH_3} * 100 + ${CMAKE_MATCH_4}")
if(NOT _version_later)
  set(_version_later 0)
endif()

project(${_name} VERSION ${_version_numbers}.${_version_month_day}.${_version_later})

option(ENABLE_FRONTEND_API "Use obs-frontend-api for UI functionality" ON)
# For the plugin's labels in OBS's status bar and its settings dialog (src/).
option(ENABLE_QT "Use Qt functionality" ON)
option(CHRONOTV_DIAGNOSTICS "Build the Sentry DSNs in, for a trial: a tag's build on GitHub has them anyway" OFF)
# For the test publisher's image (docker/Dockerfile), which alone builds it.
option(CHRONOTV_TEST_CARD "Build the test publisher's test card, chronotv-test-card.so, on Linux" OFF)

include(compilerconfig)

# x86-64-v3, for the plugin's C and C++ on x86-64, including the
# plugin-support library that helpers creates: -march=x86-64-v3, or, for MSVC,
# which has no switch by that name, /arch:AVX2, its nearest. The Rust gets its
# own flag (below). On ARM64, the compilers' baseline. Visual Studio's
# generators build for the architecture -A names (the presets'), whatever
# the host's CMAKE_SYSTEM_PROCESSOR is.
if(OS_WINDOWS)
  string(TOLOWER "${CMAKE_VS_PLATFORM_NAME}" _chronotv_architecture)
else()
  string(TOLOWER "${CMAKE_SYSTEM_PROCESSOR}" _chronotv_architecture)
endif()
if(_chronotv_architecture MATCHES "^(x64|x86_64|amd64)$")
  set(_chronotv_x86_64 ON)
  set(_chronotv_x86_64_v3 $<IF:$<C_COMPILER_ID:MSVC>,/arch:AVX2,-march=x86-64-v3>)
  add_compile_options(${_chronotv_x86_64_v3})
else()
  set(_chronotv_x86_64 OFF)
endif()

include(defaults)
include(helpers)

if(CHRONOTV_TEST_CARD AND NOT OS_LINUX)
  message(FATAL_ERROR "CHRONOTV_TEST_CARD is for the test publisher's image, which is Linux's")
endif()

add_library(${CMAKE_PROJECT_NAME} MODULE)

find_package(libobs REQUIRED)
target_link_libraries(${CMAKE_PROJECT_NAME} PRIVATE OBS::libobs)

if(ENABLE_FRONTEND_API)
  find_package(obs-frontend-api REQUIRED)
  target_link_libraries(${CMAKE_PROJECT_NAME} PRIVATE OBS::obs-frontend-api)
endif()

if(ENABLE_QT)
  find_package(Qt6 REQUIRED COMPONENTS Widgets Core)
  target_link_libraries(${CMAKE_PROJECT_NAME} PRIVATE Qt6::Core Qt6::Widgets)
  target_compile_options(
    ${CMAKE_PROJECT_NAME}
    PRIVATE $<$<C_COMPILER_ID:Clang,AppleClang>:-Wno-quoted-include-in-framework-header -Wno-comma>
  )
  set_target_properties(
    ${CMAKE_PROJECT_NAME}
    PROPERTIES AUTOMOC ON AUTOUIC ON AUTORCC ON
  )
endif()

# sentry-native (third_party/sentry-native, MIT), Sentry's SDK for C, for the
# diagnostics (AGENTS.md, "Diagnostics"). It's built as its own CMake project,
# twice, as each DLL that links it is built: the plugin's with the C runtime's
# DLL and AVX2, the custom actions' with the C runtime linked in and without
# AVX2. Only its in-process crash backend and Windows' WinHTTP, so none of its
# submodules, and never its screenshots. Its debug information goes in its
# objects (/Z7), and from them into each DLL's PDB, which Sentry gets for a
# release. Nothing of it may set the stack guarantee of the thread that starts
# it, which is OBS's or Windows Installer's. Each build's sentry.lib is in
# <its folder>/$<CONFIG>, where the diagnostics' crate takes it from
# (crates/chronotv-diagnostics/build.rs). On Linux, ChronoTV sends no
# diagnostics, and builds none of it.
if(OS_WINDOWS)
  include(ExternalProject)
  set(_chronotv_sentry_source "${CMAKE_CURRENT_SOURCE_DIR}/third_party/sentry-native")
  if(NOT EXISTS "${_chronotv_sentry_source}/CMakeLists.txt")
    message(FATAL_ERROR "third_party/sentry-native is missing: run git submodule update --init")
  endif()
  function(_chronotv_sentry_native target runtime_static flags)
    ExternalProject_Add(
      ${target}-build
      SOURCE_DIR "${_chronotv_sentry_source}"
      BINARY_DIR "${CMAKE_CURRENT_BINARY_DIR}/${target}"
      CMAKE_ARGS
        # Nothing is installed; given, so that CMake 4's CMP0225 needn't be.
        -DCMAKE_INSTALL_PREFIX=<INSTALL_DIR> -DCMAKE_POLICY_DEFAULT_CMP0141=NEW
        -DCMAKE_MSVC_DEBUG_INFORMATION_FORMAT=Embedded "-DCMAKE_C_FLAGS_INIT=${flags}" "-DCMAKE_CXX_FLAGS_INIT=${flags}"
        -DSENTRY_BACKEND=inproc -DSENTRY_TRANSPORT=winhttp -DSENTRY_SCREENSHOT=none -DSENTRY_BUILD_SHARED_LIBS=OFF
        -DSENTRY_BUILD_RUNTIMESTATIC=${runtime_static} -DSENTRY_THREAD_STACK_GUARANTEE_AUTO_INIT=OFF
        -DSENTRY_BUILD_TESTS=OFF -DSENTRY_BUILD_EXAMPLES=OFF -DSENTRY_BUILD_BENCHMARKS=OFF -DSENTRY_ENABLE_INSTALL=OFF
      BUILD_COMMAND ${CMAKE_COMMAND} --build <BINARY_DIR> --config $<CONFIG> --target sentry
      BUILD_ALWAYS ON
      CONFIGURE_HANDLED_BY_BUILD ON
      INSTALL_COMMAND ""
    )
  endfunction()
  if(_chronotv_x86_64)
    _chronotv_sentry_native(chronotv-sentry OFF "/arch:AVX2")
  else()
    _chronotv_sentry_native(chronotv-sentry OFF "")
  endif()
  _chronotv_sentry_native(chronotv-msi-ca-sentry ON "")
endif()

# The release every event names, chronotv@<version>, with +<commit> for
# any build but a tag's; and whether the DSNs are built in, which only a tag's
# build on GitHub and a trial's are, as in Warlock (PRIVACY.md: a build from
# source sends nothing). A commit or a checkout configures again, for the
# commit.
execute_process(
  COMMAND git rev-parse --short=12 HEAD
  WORKING_DIRECTORY "${CMAKE_CURRENT_SOURCE_DIR}"
  OUTPUT_VARIABLE _chronotv_commit
  OUTPUT_STRIP_TRAILING_WHITESPACE
  ERROR_QUIET
)
foreach(_chronotv_git_file IN ITEMS HEAD logs/HEAD)
  execute_process(
    COMMAND git rev-parse --path-format=absolute --git-path ${_chronotv_git_file}
    WORKING_DIRECTORY "${CMAKE_CURRENT_SOURCE_DIR}"
    OUTPUT_VARIABLE _chronotv_git_path
    OUTPUT_STRIP_TRAILING_WHITESPACE
    ERROR_QUIET
  )
  if(EXISTS "${_chronotv_git_path}")
    set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${_chronotv_git_path}")
  endif()
endforeach()
if("$ENV{GITHUB_REF_TYPE}" STREQUAL "tag")
  set(_chronotv_tagged ON)
else()
  set(_chronotv_tagged OFF)
endif()
if(_chronotv_tagged OR NOT _chronotv_commit)
  set(_chronotv_release "chronotv@${PLUGIN_VERSION}")
else()
  set(_chronotv_release "chronotv@${PLUGIN_VERSION}+${_chronotv_commit}")
endif()
if(_chronotv_tagged)
  set(_chronotv_environment production)
else()
  set(_chronotv_environment development)
endif()
if(_chronotv_tagged OR CHRONOTV_DIAGNOSTICS)
  set(_chronotv_dsns 1)
else()
  set(_chronotv_dsns 0)
endif()
message(
  STATUS
  "Diagnostics: release ${_chronotv_release}, environment ${_chronotv_environment}, DSNs built in ${_chronotv_dsns}"
)

# The Rust (Cargo.toml, crates/), which Corrosion (third_party/corrosion, MIT)
# has cargo build, as a target of this build: the plugin, a static library
# that's linked into chronotv.dll or chronotv.so below, on Windows the
# installer's custom actions, a DLL, and with CHRONOTV_TEST_CARD the test
# card, a static library too. Cargo builds them in one folder of its own,
# under this build's.
if(NOT EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/third_party/corrosion/CMakeLists.txt")
  message(FATAL_ERROR "third_party/corrosion is missing: run git submodule update --init")
endif()
add_subdirectory(third_party/corrosion EXCLUDE_FROM_ALL)
set(_chronotv_crates chronotv-plugin)
if(OS_WINDOWS)
  list(APPEND _chronotv_crates chronotv-msi-ca)
endif()
if(CHRONOTV_TEST_CARD)
  list(APPEND _chronotv_crates chronotv-test-card)
endif()
corrosion_import_crate(MANIFEST_PATH Cargo.toml LOCKED CRATES ${_chronotv_crates})

# libobs's bindings are generated from the headers of the OBS that this build
# links (crates/chronotv-obs-sys/build.rs), which it finds through this list.
set(_chronotv_obs_include "${CMAKE_CURRENT_BINARY_DIR}/obs-include.txt")
set(_chronotv_obs_targets OBS::libobs)
if(ENABLE_FRONTEND_API)
  list(APPEND _chronotv_obs_targets OBS::obs-frontend-api)
endif()
set(_chronotv_obs_directories "")
foreach(_chronotv_obs_target IN LISTS _chronotv_obs_targets)
  list(APPEND _chronotv_obs_directories "$<TARGET_PROPERTY:${_chronotv_obs_target},INTERFACE_INCLUDE_DIRECTORIES>")
endforeach()
file(
  GENERATE OUTPUT
  "${_chronotv_obs_include}"
  CONTENT "$<JOIN:$<REMOVE_DUPLICATES:${_chronotv_obs_directories}>,\n>\n"
)

# What every crate is built with: its build of sentry-native, which has to be
# there first, the custom actions' their own, and what the diagnostics name
# (above).
foreach(_chronotv_crate IN LISTS _chronotv_crates)
  string(REPLACE "-" "_" _chronotv_crate "${_chronotv_crate}")
  if(OS_WINDOWS)
    if(_chronotv_crate STREQUAL chronotv_msi_ca)
      set(_chronotv_crate_sentry chronotv-msi-ca-sentry)
    else()
      set(_chronotv_crate_sentry chronotv-sentry)
    endif()
    add_dependencies(cargo-prebuild_${_chronotv_crate} ${_chronotv_crate_sentry}-build)
    corrosion_set_env_vars(
      ${_chronotv_crate}
      "CHRONOTV_SENTRY_LIB_DIR=${CMAKE_CURRENT_BINARY_DIR}/${_chronotv_crate_sentry}/$<CONFIG>"
    )
  endif()
  corrosion_set_env_vars(
    ${_chronotv_crate}
    "CHRONOTV_RELEASE=${_chronotv_release}"
    "CHRONOTV_ENVIRONMENT=${_chronotv_environment}"
    "CHRONOTV_DSNS=${_chronotv_dsns}"
  )
  # Beside the rest of what this build makes, by configuration, where the
  # installer takes them from (installer/src/main.rs).
  set_target_properties(
    ${_chronotv_crate}
    PROPERTIES
      ARCHIVE_OUTPUT_DIRECTORY "${CMAKE_CURRENT_BINARY_DIR}"
      LIBRARY_OUTPUT_DIRECTORY "${CMAKE_CURRENT_BINARY_DIR}"
      PDB_OUTPUT_DIRECTORY "${CMAKE_CURRENT_BINARY_DIR}"
  )
endforeach()

# FFmpeg, which the receiver decodes with (crates/chronotv-receive), OBS's
# own. Its headers are what ffmpeg-sys-next makes its bindings from, in
# FFMPEG_DIR's include folder, and its libraries what chronotv.dll or
# chronotv.so links (below), from its lib folder.
set(_chronotv_ffmpeg_libraries avformat avcodec swscale avutil)
if(OS_WINDOWS)
  # obs-deps', among the prefixes the bootstrap downloads, the build OBS
  # ships. Its DLLs are what the crate's tests load (test/CMakeLists.txt).
  find_path(
    _chronotv_ffmpeg_include
    libavcodec/avcodec.h
    PATHS ${CMAKE_PREFIX_PATH}
    PATH_SUFFIXES include
    NO_DEFAULT_PATH
    REQUIRED
  )
  cmake_path(GET _chronotv_ffmpeg_include PARENT_PATH _chronotv_ffmpeg_dir)
else()
  # The system's, which OBS on Linux links: pkg-config finds it. FFMPEG_DIR
  # wants one folder with both, which a distribution's multiarch layout
  # doesn't have (Ubuntu's headers are in /usr/include/<triplet>), so it's
  # one of this build's, of links to them. It has to be set: Cargo would take
  # .cargo/config.toml's, obs-deps' folder on Windows, in its place.
  find_package(PkgConfig REQUIRED)
  pkg_check_modules(_chronotv_ffmpeg REQUIRED IMPORTED_TARGET libavformat libavcodec libswscale libavutil)
  pkg_get_variable(_chronotv_ffmpeg_includedir libavcodec includedir)
  pkg_get_variable(_chronotv_ffmpeg_libdir libavcodec libdir)
  set(_chronotv_ffmpeg_dir "${CMAKE_CURRENT_BINARY_DIR}/ffmpeg")
  file(MAKE_DIRECTORY "${_chronotv_ffmpeg_dir}")
  file(CREATE_LINK "${_chronotv_ffmpeg_includedir}" "${_chronotv_ffmpeg_dir}/include" SYMBOLIC)
  file(CREATE_LINK "${_chronotv_ffmpeg_libdir}" "${_chronotv_ffmpeg_dir}/lib" SYMBOLIC)
endif()
message(STATUS "FFmpeg: ${_chronotv_ffmpeg_dir}")

# The plugin. OBS's headers are for libobs's bindings, and FFmpeg's for the
# receiver's. On x86-64, x86-64-v3, as its C and C++ are (above).
corrosion_set_env_vars(
  chronotv_plugin
  "CHRONOTV_OBS_INCLUDE=${_chronotv_obs_include}"
  "FFMPEG_DIR=${_chronotv_ffmpeg_dir}"
)
if(_chronotv_x86_64)
  corrosion_add_target_rustflags(chronotv_plugin -Ctarget-cpu=x86-64-v3)
endif()

# chronotv.dll or chronotv.so: OBS's module macros, which are C's
# (src/module.c), the status bar's labels, the settings dialog, the
# conversion's dialog and the title bar's version, which are Qt's, so C++
# (src/status-bar.cpp, src/settings-dialog.cpp, src/convert-dialog.cpp,
# src/title-bar.cpp), on Linux the warnings' message box too
# (src/warning-dialog.cpp), and the Rust, which brings sentry-native with it
# on Windows. What sentry-native's CMakeLists links on Windows
# (_SENTRY_PLATFORM_LIBS) and advapi32, which it reads the registry with, are
# this link's to name, since a static library names none, and so are FFmpeg's
# libraries. On Windows, those name FFmpeg's DLLs by the names OBS 33 has them
# under, which carry FFmpeg's major versions, so an OBS with another FFmpeg
# can't load the plugin, as Parker accepted (2026-12-10; AGENTS.md,
# "Receiving"). On Linux, its libraries' sonames do the same.
target_sources(
  ${CMAKE_PROJECT_NAME}
  PRIVATE src/module.c src/status-bar.cpp src/settings-dialog.cpp src/title-bar.cpp src/convert-dialog.cpp
)
target_link_libraries(${CMAKE_PROJECT_NAME} PRIVATE chronotv_plugin)
# The Rust calls obs_log(), which plugin-support defines (helpers_common.cmake),
# so it goes after the Rust on the link line: GNU ld looks in a static library
# only for what's still missing as it gets to it. MSVC's linker looks in every
# library, whatever their order. Left to set_target_properties_plugin(), it
# came first, and chronotv.so didn't load: "undefined symbol: obs_log".
# Corrosion's own call makes the Rust's static library, not the target around
# it, depend on plugin-support, which puts it after.
corrosion_link_libraries(chronotv_plugin plugin-support)
if(OS_WINDOWS)
  target_link_libraries(
    ${CMAKE_PROJECT_NAME}
    PRIVATE dbghelp shlwapi version winhttp synchronization advapi32
  )
  foreach(_chronotv_ffmpeg_library IN LISTS _chronotv_ffmpeg_libraries)
    find_library(
      _chronotv_${_chronotv_ffmpeg_library}
      ${_chronotv_ffmpeg_library}
      PATHS "${_chronotv_ffmpeg_dir}/lib"
      NO_DEFAULT_PATH
      REQUIRED
    )
    target_link_libraries(${CMAKE_PROJECT_NAME} PRIVATE "${_chronotv_${_chronotv_ffmpeg_library}}")
  endforeach()
else()
  target_sources(${CMAKE_PROJECT_NAME} PRIVATE src/warning-dialog.cpp)
  target_link_libraries(${CMAKE_PROJECT_NAME} PRIVATE PkgConfig::_chronotv_ffmpeg)
endif()

set_target_properties_plugin(${CMAKE_PROJECT_NAME} PROPERTIES OUTPUT_NAME ${_name})

# chronotv-test-card.so, the test publisher's test card, a module of its own
# so that the plugin that's released never carries it: OBS's module macros
# (src/test-card.c) and its Rust (crates/chronotv-test-card), which runs an
# FFmpeg filtergraph, so libavfilter too. Its log lines and its texts are its
# own, so it has a plugin-support of its own, under its own name, which goes
# after the Rust on the link line, as the plugin's does (above). Installed as
# set_target_properties_plugin() installs a module (cmake/linux/helpers.cmake).
if(CHRONOTV_TEST_CARD)
  pkg_check_modules(_chronotv_avfilter REQUIRED IMPORTED_TARGET libavfilter)
  corrosion_set_env_vars(
    chronotv_test_card
    "CHRONOTV_OBS_INCLUDE=${_chronotv_obs_include}"
    "FFMPEG_DIR=${_chronotv_ffmpeg_dir}"
  )
  if(_chronotv_x86_64)
    corrosion_add_target_rustflags(chronotv_test_card -Ctarget-cpu=x86-64-v3)
  endif()
  block(SCOPE_FOR VARIABLES)
    set(CMAKE_PROJECT_NAME chronotv-test-card)
    configure_file(src/plugin-support.c.in chronotv-test-card-support.c @ONLY)
  endblock()
  add_library(chronotv-test-card-support STATIC "${CMAKE_CURRENT_BINARY_DIR}/chronotv-test-card-support.c")
  target_include_directories(chronotv-test-card-support PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/src")
  set_property(TARGET chronotv-test-card-support PROPERTY POSITION_INDEPENDENT_CODE ON)

  add_library(chronotv-test-card MODULE src/test-card.c)
  target_link_libraries(
    chronotv-test-card
    PRIVATE
      OBS::libobs
      chronotv_test_card
      chronotv-test-card-support
      PkgConfig::_chronotv_ffmpeg
      PkgConfig::_chronotv_avfilter
  )
  corrosion_link_libraries(chronotv_test_card chronotv-test-card-support)
  set_target_properties(chronotv-test-card PROPERTIES PREFIX "")
  install(TARGETS chronotv-test-card LIBRARY DESTINATION ${CMAKE_INSTALL_LIBDIR}/obs-plugins)
  install(
    DIRECTORY "${CMAKE_CURRENT_SOURCE_DIR}/crates/chronotv-test-card/data/"
    DESTINATION ${CMAKE_INSTALL_DATAROOTDIR}/obs/obs-plugins/chronotv-test-card
  )
endif()

if(OS_WINDOWS)
  # The installer's custom actions, which Windows Installer loads from the
  # package, as ChronoTV is removed too, when the Visual C++ runtime may be
  # gone. So the C runtime is linked in. They check for AVX2 too, so they're
  # built without it: setup runs them on processors the plugin can't run on,
  # to say so.
  corrosion_add_target_rustflags(chronotv_msi_ca -Ctarget-feature=+crt-static)
endif()

# The tests are cargo's, and CTest runs them (test/CMakeLists.txt).
enable_testing()
add_subdirectory(test)
