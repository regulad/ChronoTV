cmake_minimum_required(VERSION 3.28...3.30)

include("${CMAKE_CURRENT_SOURCE_DIR}/cmake/common/bootstrap.cmake" NO_POLICY_SCOPE)

project(${_name} VERSION ${_version})

option(ENABLE_FRONTEND_API "Use obs-frontend-api for UI functionality" ON)
option(ENABLE_QT "Use Qt functionality" OFF)
option(ENABLE_TESTS "Build the tests in test/, which run without OBS" OFF)

include(compilerconfig)

# x86-64-v3, for every target here, including the plugin-support library that
# helpers creates. MSVC has no switch by that name; /arch:AVX2 is its nearest.
add_compile_options($<$<C_COMPILER_ID:MSVC>:/arch:AVX2>)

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
  find_package(Qt6 COMPONENTS Widgets Core)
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
# the tests and the installer's custom actions build it too.
add_library(openclockinject-timesync STATIC src/timesync.c)
target_include_directories(openclockinject-timesync PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/src")
target_link_libraries(openclockinject-timesync PUBLIC advapi32)
target_link_libraries(${CMAKE_PROJECT_NAME} PRIVATE openclockinject-timesync)

target_sources(${CMAKE_PROJECT_NAME} PRIVATE src/clock.c src/plugin-main.c src/timesync-warning.c)

set_target_properties_plugin(${CMAKE_PROJECT_NAME} PROPERTIES OUTPUT_NAME ${_name})

if(ENABLE_TESTS)
  enable_testing()
  add_subdirectory(test)
endif()
