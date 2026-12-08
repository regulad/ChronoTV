cmake_minimum_required(VERSION 3.28...3.30)

include("${CMAKE_CURRENT_SOURCE_DIR}/cmake/common/bootstrap.cmake" NO_POLICY_SCOPE)

project(${_name} VERSION ${_version})

option(ENABLE_FRONTEND_API "Use obs-frontend-api for UI functionality" ON)
# For the clock in OBS's status bar (src/status-bar.cpp).
option(ENABLE_QT "Use Qt functionality" ON)
option(ENABLE_TESTS "Build the tests in test/, which run without OBS" OFF)
option(OCI_DIAGNOSTICS "Build the Sentry DSNs in, for a trial: a tag's build on GitHub has them anyway" OFF)

include(compilerconfig)

# x86-64-v3, for every target here but the installer's custom actions (below),
# including the plugin-support library that helpers creates. MSVC has no switch
# by that name; /arch:AVX2 is its nearest.
set(_oci_x86_64_v3 $<$<C_COMPILER_ID:MSVC>:/arch:AVX2>)
add_compile_options(${_oci_x86_64_v3})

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

# The bitstream and the time code don't depend on libobs, so the tests build
# them without OBS.
add_library(openclockinject-bitstream STATIC src/bitstream.c src/timestamp.c)
target_include_directories(openclockinject-bitstream PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/src")
target_link_libraries(${CMAKE_PROJECT_NAME} PRIVATE openclockinject-bitstream)

# The clock check reads Windows Time's settings and state without libobs, so
# the tests build it too, and the installer's custom actions compile it in
# (below). PDH reads Windows Time's performance counters.
add_library(openclockinject-timesync STATIC src/timesync.c)
target_include_directories(openclockinject-timesync PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/src")
target_link_libraries(openclockinject-timesync PUBLIC advapi32 pdh)
target_link_libraries(${CMAKE_PROJECT_NAME} PRIVATE openclockinject-timesync)

# sentry-native (third_party/sentry-native, MIT), Sentry's SDK for C, for the
# diagnostics (AGENTS.md, "Diagnostics"). It's built as its own CMake project,
# twice, as each DLL that links it is built: the plugin's with the C runtime's
# DLL and AVX2, the custom actions' with the C runtime linked in and without
# AVX2. Only its in-process crash backend and Windows' WinHTTP, so none of its
# submodules, and never its screenshots. Its debug information goes in its
# objects (/Z7), and from them into each DLL's PDB, which Sentry gets for a
# release. Nothing of it may set the stack guarantee of the thread that starts
# it, which is OBS's or Windows Installer's.
include(ExternalProject)
set(_oci_sentry_source "${CMAKE_CURRENT_SOURCE_DIR}/third_party/sentry-native")
if(NOT EXISTS "${_oci_sentry_source}/CMakeLists.txt")
  message(FATAL_ERROR "third_party/sentry-native is missing: run git submodule update --init")
endif()
function(_oci_sentry_native target runtime_static flags)
  set(_binary "${CMAKE_CURRENT_BINARY_DIR}/${target}")
  ExternalProject_Add(
    ${target}-build
    SOURCE_DIR "${_oci_sentry_source}"
    BINARY_DIR "${_binary}"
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
  add_library(${target} INTERFACE)
  add_dependencies(${target} ${target}-build)
  target_include_directories(${target} INTERFACE "${_oci_sentry_source}/include")
  target_compile_definitions(${target} INTERFACE SENTRY_BUILD_STATIC)
  # What sentry-native's CMakeLists links on Windows (_SENTRY_PLATFORM_LIBS),
  # and advapi32, which it reads the registry with.
  target_link_libraries(
    ${target}
    INTERFACE "${_binary}/$<CONFIG>/sentry.lib" dbghelp shlwapi version winhttp synchronization advapi32
  )
endfunction()
_oci_sentry_native(openclockinject-sentry OFF "/arch:AVX2")
_oci_sentry_native(openclockinject-msi-ca-sentry ON "")

# The release every event names, openclockinject@<version>, with +<commit> for
# any build but a tag's; and whether the DSNs are built in, which only a tag's
# build on GitHub and a trial's are, as in Warlock (PRIVACY.md: a build from
# source sends nothing). A commit or a checkout configures again, for the
# commit.
execute_process(
  COMMAND git rev-parse --short=12 HEAD
  WORKING_DIRECTORY "${CMAKE_CURRENT_SOURCE_DIR}"
  OUTPUT_VARIABLE _oci_commit
  OUTPUT_STRIP_TRAILING_WHITESPACE
  ERROR_QUIET
)
foreach(_oci_git_file IN ITEMS HEAD logs/HEAD)
  execute_process(
    COMMAND git rev-parse --path-format=absolute --git-path ${_oci_git_file}
    WORKING_DIRECTORY "${CMAKE_CURRENT_SOURCE_DIR}"
    OUTPUT_VARIABLE _oci_git_path
    OUTPUT_STRIP_TRAILING_WHITESPACE
    ERROR_QUIET
  )
  if(EXISTS "${_oci_git_path}")
    set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${_oci_git_path}")
  endif()
endforeach()
if("$ENV{GITHUB_REF_TYPE}" STREQUAL "tag")
  set(_oci_tagged ON)
else()
  set(_oci_tagged OFF)
endif()
if(_oci_tagged OR NOT _oci_commit)
  set(_oci_release "openclockinject@${PROJECT_VERSION}")
else()
  set(_oci_release "openclockinject@${PROJECT_VERSION}+${_oci_commit}")
endif()
if(_oci_tagged)
  set(_oci_environment production)
else()
  set(_oci_environment development)
endif()
if(_oci_tagged OR OCI_DIAGNOSTICS)
  set(_oci_dsns 1)
else()
  set(_oci_dsns 0)
endif()
message(STATUS "Diagnostics: release ${_oci_release}, environment ${_oci_environment}, DSNs built in ${_oci_dsns}")
set(
  _oci_diagnostics_definitions
  OCI_RELEASE="${_oci_release}"
  OCI_ENVIRONMENT="${_oci_environment}"
  OCI_DSNS=${_oci_dsns}
)

# The diagnostics, which don't depend on libobs, so the tests build them too,
# and the installer's custom actions compile them in (below).
add_library(openclockinject-diagnostics STATIC src/diagnostics.c)
target_include_directories(openclockinject-diagnostics PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/src")
target_compile_definitions(openclockinject-diagnostics PRIVATE ${_oci_diagnostics_definitions})
target_link_libraries(openclockinject-diagnostics PUBLIC openclockinject-sentry openclockinject-timesync)
target_link_libraries(${CMAKE_PROJECT_NAME} PRIVATE openclockinject-diagnostics)

target_sources(
  ${CMAKE_PROJECT_NAME}
  PRIVATE src/clock.c src/clock-status.c src/dialog.c src/plugin-main.c src/status-bar.cpp src/timesync-warning.c
)
target_compile_definitions(${CMAKE_PROJECT_NAME} PRIVATE OCI_DSNS=${_oci_dsns})

set_target_properties_plugin(${CMAKE_PROJECT_NAME} PROPERTIES OUTPUT_NAME ${_name})

# The installer's custom actions, which Windows Installer loads from the
# package, as OpenClockInject is removed too, when the Visual C++ runtime may
# be gone. So the C runtime is linked in, and the clock check and the
# diagnostics compiled in with it: their libraries use the DLL runtime, as the
# plugin does. They check for AVX2 too, so they're compiled without it: setup
# runs them on processors the plugin can't run on, to say so.
if(WIN32)
  add_library(openclockinject-msi-ca SHARED src/msi-ca.c src/timesync.c src/diagnostics.c)
  set_target_properties(openclockinject-msi-ca PROPERTIES MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")
  get_target_property(_oci_options openclockinject-msi-ca COMPILE_OPTIONS)
  list(REMOVE_ITEM _oci_options ${_oci_x86_64_v3})
  set_target_properties(openclockinject-msi-ca PROPERTIES COMPILE_OPTIONS "${_oci_options}")
  target_compile_definitions(openclockinject-msi-ca PRIVATE ${_oci_diagnostics_definitions})
  target_link_libraries(openclockinject-msi-ca PRIVATE advapi32 msi pdh openclockinject-msi-ca-sentry)
endif()

if(ENABLE_TESTS)
  enable_testing()
  add_subdirectory(test)
endif()
