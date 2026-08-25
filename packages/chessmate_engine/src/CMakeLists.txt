cmake_minimum_required(VERSION 3.10)

project(chessmate_engine_library VERSION 0.1.0 LANGUAGES CXX)

# C++14, not 17, and deliberately so. Stockfish 11 predates std::clamp and
# defines its own in bitboard.h; under C++17 the two are ambiguous wherever the
# file also does `using namespace std`. Building at 14 keeps the vendored source
# untouched, which is what makes a version bump a clean re-copy. Nothing in
# sf_bridge.cpp needs anything newer than C++11.
set(CMAKE_CXX_STANDARD 14)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

file(GLOB STOCKFISH_SOURCES
  "${CMAKE_CURRENT_SOURCE_DIR}/stockfish/*.cpp"
  "${CMAKE_CURRENT_SOURCE_DIR}/stockfish/syzygy/*.cpp"
)

add_library(chessmate_engine SHARED
  ${STOCKFISH_SOURCES}
  "${CMAKE_CURRENT_SOURCE_DIR}/sf_bridge.cpp"
)

set_target_properties(chessmate_engine PROPERTIES OUTPUT_NAME "chessmate_engine")

target_include_directories(chessmate_engine PRIVATE
  "${CMAKE_CURRENT_SOURCE_DIR}"
  "${CMAKE_CURRENT_SOURCE_DIR}/stockfish"
)

# NDEBUG strips Stockfish's asserts, which are hot-path expensive.
# USE_POPCNT and USE_PEXT are deliberately NOT set: they are x86 instructions
# and every phone we target is arm64.
target_compile_definitions(chessmate_engine PUBLIC DART_SHARED_LIB)
target_compile_definitions(chessmate_engine PRIVATE NDEBUG)

# Exceptions stay enabled: std::thread and std::condition_variable in the bridge
# can throw, and disabling them would turn that into a hard abort.
target_compile_options(chessmate_engine PRIVATE -O3 -Wno-everything)

if (ANDROID)
  # Android 15 ships 16 KB memory pages; without this the library will not load
  # on those devices.
  target_link_options(chessmate_engine PRIVATE "-Wl,-z,max-page-size=16384")
  find_library(log-lib log)
  target_link_libraries(chessmate_engine ${log-lib})
endif()
