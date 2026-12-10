cmake_minimum_required(VERSION 3.28...3.30)

include("${CMAKE_CURRENT_SOURCE_DIR}/cmake/common/bootstrap.cmake" NO_POLICY_SCOPE)

project(${_name} VERSION ${_version})

option(ENABLE_FRONTEND_API "Use obs-frontend-api for UI functionality" ON)
# For the clock in OBS's status bar (src/status-bar.cpp).
option(ENABLE_QT "Use Qt functionality" ON)
option(CHRONOTV_DIAGNOSTICS "Build the Sentry DSNs in, for a trial: a tag's build on GitHub has them anyway" OFF)
option(CHRONOTV_DISCIPLINED_CLOCK "Build the disciplined clock's prototype in, which steers OBS's clock" OFF)
option(CHRONOTV_RECEIVER "Build the receiver's module too, a prototype, which links OBS's FFmpeg" OFF)

include(compilerconfig)

# x86-64-v3, for the plugin's C and C++, including the plugin-support library
# that helpers creates. MSVC has no switch by that name; /arch:AVX2 is its
# nearest. The Rust gets its own flag (below).
set(_chronotv_x86_64_v3 $<$<C_COMPILER_ID:MSVC>:/arch:AVX2>)
add_compile_options(${_chronotv_x86_64_v3})

include(defaults)
include(helpers)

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
# (crates/chronotv-diagnostics/build.rs).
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
_chronotv_sentry_native(chronotv-sentry OFF "/arch:AVX2")
_chronotv_sentry_native(chronotv-msi-ca-sentry ON "")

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
  set(_chronotv_release "chronotv@${PROJECT_VERSION}")
else()
  set(_chronotv_release "chronotv@${PROJECT_VERSION}+${_chronotv_commit}")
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
# that's linked into chronotv.dll below, the installer's custom actions, a
# DLL, and, where it's asked for, the receiver's module, a static library that's
# linked into chronotv-receiver.dll. Cargo builds them in one folder of its
# own, under this build's.
if(NOT EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/third_party/corrosion/CMakeLists.txt")
  message(FATAL_ERROR "third_party/corrosion is missing: run git submodule update --init")
endif()
add_subdirectory(third_party/corrosion EXCLUDE_FROM_ALL)
set(_chronotv_crates chronotv-plugin chronotv-msi-ca)
if(CHRONOTV_RECEIVER)
  list(APPEND _chronotv_crates chronotv-receiver-plugin)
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
# there first, the custom actions' their own and the modules' the plugin's,
# and what the diagnostics name (above).
foreach(_chronotv_crate IN LISTS _chronotv_crates)
  string(REPLACE "-" "_" _chronotv_crate "${_chronotv_crate}")
  if(_chronotv_crate STREQUAL chronotv_msi_ca)
    set(_chronotv_crate_sentry chronotv-msi-ca-sentry)
  else()
    set(_chronotv_crate_sentry chronotv-sentry)
  endif()
  add_dependencies(cargo-prebuild_${_chronotv_crate} ${_chronotv_crate_sentry}-build)
  corrosion_set_env_vars(
    ${_chronotv_crate}
    "CHRONOTV_SENTRY_LIB_DIR=${CMAKE_CURRENT_BINARY_DIR}/${_chronotv_crate_sentry}/$<CONFIG>"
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

# The plugin: x86-64-v3, as its C and C++ are (above), and with the disciplined
# clock only where it's asked for (crates/chronotv-plugin/src/disciplined_clock.rs).
# OBS's headers are for libobs's bindings, which it and the receiver's module
# are built on.
if(CHRONOTV_DISCIPLINED_CLOCK)
  set(_chronotv_disciplined_clock 1)
else()
  set(_chronotv_disciplined_clock 0)
endif()
message(STATUS "Disciplined clock: built in ${_chronotv_disciplined_clock}")
corrosion_set_env_vars(
  chronotv_plugin
  "CHRONOTV_OBS_INCLUDE=${_chronotv_obs_include}"
  "CHRONOTV_DISCIPLINED_CLOCK=${_chronotv_disciplined_clock}"
)
corrosion_add_target_rustflags(chronotv_plugin -Ctarget-cpu=x86-64-v3)

# FFmpeg, which the receiver decodes with (crates/chronotv-receive): obs-deps',
# among the prefixes the bootstrap downloads, the build OBS ships. Its headers
# are what ffmpeg-sys-next makes its bindings from, and its DLLs what the
# crate's tests load (test/CMakeLists.txt), whether or not the receiver's
# module is built.
find_path(
  _chronotv_ffmpeg_include
  libavcodec/avcodec.h
  PATHS ${CMAKE_PREFIX_PATH}
  PATH_SUFFIXES include
  NO_DEFAULT_PATH
  REQUIRED
)
cmake_path(GET _chronotv_ffmpeg_include PARENT_PATH _chronotv_ffmpeg_dir)
message(STATUS "FFmpeg: ${_chronotv_ffmpeg_dir}; the receiver's module built ${CHRONOTV_RECEIVER}")

# chronotv.dll: OBS's module macros, which are C's (src/module.c), the status
# bar's label, which is Qt's, so C++ (src/status-bar.cpp), and the Rust, which
# brings sentry-native with it. What sentry-native's CMakeLists links on
# Windows (_SENTRY_PLATFORM_LIBS) and advapi32, which it reads the registry
# with, are this link's to name, since a static library names none.
target_sources(${CMAKE_PROJECT_NAME} PRIVATE src/module.c src/status-bar.cpp)
target_link_libraries(
  ${CMAKE_PROJECT_NAME}
  PRIVATE chronotv_plugin dbghelp shlwapi version winhttp synchronization advapi32
)

set_target_properties_plugin(${CMAKE_PROJECT_NAME} PROPERTIES OUTPUT_NAME ${_name})

# chronotv-receiver.dll, the receiver's module, a prototype that's built only
# where it's asked for (AGENTS.md, "Receiving"). It's a module of its own
# because it imports FFmpeg's DLLs by the names OBS 33 has them under, which
# carry FFmpeg's major versions: an OBS with another FFmpeg can't load it, and
# loads chronotv.dll, which imports none of them, all the same. Like
# chronotv.dll, it's libobs's module macros, in C, and the Rust, with what that
# needs named here, FFmpeg's import libraries too.
if(CHRONOTV_RECEIVER)
  set(_chronotv_receiver chronotv-receiver)
  corrosion_set_env_vars(
    chronotv_receiver_plugin
    "CHRONOTV_OBS_INCLUDE=${_chronotv_obs_include}"
    "FFMPEG_DIR=${_chronotv_ffmpeg_dir}"
  )
  corrosion_add_target_rustflags(chronotv_receiver_plugin -Ctarget-cpu=x86-64-v3)

  # The template's plugin-support.c and version resource again, under this
  # module's name, which its lines in OBS's log go by.
  block()
    set(CMAKE_PROJECT_NAME ${_chronotv_receiver})
    set(PROJECT_NAME ${_chronotv_receiver})
    string(TIMESTAMP CURRENT_YEAR "%Y")
    configure_file(src/plugin-support.c.in ${_chronotv_receiver}-support.c @ONLY)
    configure_file(cmake/windows/resources/resource.rc.in ${_chronotv_receiver}.rc)
  endblock()
  add_library(${_chronotv_receiver} MODULE)
  target_sources(
    ${_chronotv_receiver}
    PRIVATE
      crates/chronotv-receiver-plugin/src/module.c
      "${CMAKE_CURRENT_BINARY_DIR}/${_chronotv_receiver}-support.c"
      "${CMAKE_CURRENT_BINARY_DIR}/${_chronotv_receiver}.rc"
  )
  target_include_directories(${_chronotv_receiver} PRIVATE src)
  target_link_libraries(
    ${_chronotv_receiver}
    PRIVATE OBS::libobs chronotv_receiver_plugin dbghelp shlwapi version winhttp synchronization advapi32
  )
  foreach(_chronotv_ffmpeg_library IN ITEMS avformat avcodec swscale avutil)
    find_library(
      _chronotv_${_chronotv_ffmpeg_library}
      ${_chronotv_ffmpeg_library}
      PATHS "${_chronotv_ffmpeg_dir}/lib"
      NO_DEFAULT_PATH
      REQUIRED
    )
    target_link_libraries(${_chronotv_receiver} PRIVATE "${_chronotv_${_chronotv_ffmpeg_library}}")
  endforeach()

  # As cmake --install lays the plugin out (cmake/windows/helpers.cmake): the
  # module in a folder of its own name, beside its data.
  install(
    TARGETS ${_chronotv_receiver}
    RUNTIME DESTINATION "${_chronotv_receiver}"
    LIBRARY DESTINATION "${_chronotv_receiver}"
  )
  install(DIRECTORY crates/chronotv-receiver-plugin/data/ DESTINATION "${_chronotv_receiver}/data")
endif()

# The installer's custom actions, which Windows Installer loads from the
# package, as ChronoTV is removed too, when the Visual C++ runtime may be
# gone. So the C runtime is linked in. They check for AVX2 too, so they're
# built without it: setup runs them on processors the plugin can't run on, to
# say so.
corrosion_add_target_rustflags(chronotv_msi_ca -Ctarget-feature=+crt-static)

# The tests are cargo's, and CTest runs them (test/CMakeLists.txt).
enable_testing()
add_subdirectory(test)
