#
# Builds vendored Stockfish 11 and our UCI bridge into the iOS app.
#
# ios/Classes holds one-line stubs that #include the real sources under src/,
# which is also what Android compiles through src/CMakeLists.txt. CocoaPods
# will not glob outside the pod root and does not follow symlinks, so the stubs
# are how one copy of Stockfish serves both platforms. Regenerate them with
# tool/generate_ios_sources.sh after changing anything in src/.
#
Pod::Spec.new do |s|
  s.name             = 'chessmate_engine'
  s.version          = '0.1.0'
  s.summary          = 'Stockfish 11 UCI bridge for ChessMate.'
  s.description      = 'Vendored Stockfish 11 plus a C bridge that drives its UCI loop over in-memory streams.'
  s.homepage         = 'https://github.com/REPLACE_ME/chessmate'
  s.license          = { :type => 'GPL-3.0-or-later', :file => '../src/stockfish/COPYING.txt' }
  s.author           = { 'ChessMate' => 'noreply@chessmate.invalid' }
  s.source           = { :path => '.' }

  s.source_files = 'Classes/*.cpp'
  s.requires_arc = false
  s.libraries    = 'c++'

  s.dependency 'Flutter'
  s.platform = :ios, '13.0'

  s.pod_target_xcconfig = {
    'DEFINES_MODULE' => 'YES',
    # C++14, not 17 — Stockfish 11 defines its own clamp(). Same reason as the
    # CMake build; see src/CMakeLists.txt.
    'CLANG_CXX_LANGUAGE_STANDARD' => 'c++14',
    'CLANG_CXX_LIBRARY' => 'libc++',
    'GCC_PREPROCESSOR_DEFINITIONS' => 'NDEBUG=1 DART_SHARED_LIB=1',
    # sf_bridge.cpp includes "stockfish/x.h"; Stockfish's own files include
    # "x.h" directly, so both roots have to be searchable.
    # The stubs include out of the pod root, and Stockfish's own files include
    # each other by bare name, so both src roots have to be searchable.
    'HEADER_SEARCH_PATHS' => '"$(PODS_TARGET_SRCROOT)/../src" "$(PODS_TARGET_SRCROOT)/../src/stockfish"',
    'GCC_WARN_INHIBIT_ALL_WARNINGS' => 'YES',
    'GCC_OPTIMIZATION_LEVEL' => '3',
  }
end
