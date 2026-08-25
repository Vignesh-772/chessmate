import 'dart:ffi';
import 'dart:io';

import 'package:ffi/ffi.dart';

typedef _VoidNative = Void Function();
typedef _Void = void Function();
typedef _SendNative = Void Function(Pointer<Utf8>);
typedef _Send = void Function(Pointer<Utf8>);
typedef _ReadNative = Pointer<Utf8> Function();
typedef _Read = Pointer<Utf8> Function();
typedef _FreeNative = Void Function(Pointer<Utf8>);
typedef _Free = void Function(Pointer<Utf8>);

/// Thin FFI wrapper over `src/sf_bridge.cpp`.
///
/// Every method here maps to one C function; the UCI conversation lives in
/// [StockfishEngine]. Keeping them apart means the protocol can be exercised
/// without a native library present.
class StockfishBindings {
  StockfishBindings._(this._lib)
      : start = _lib.lookupFunction<_VoidNative, _Void>('chessmate_sf_start'),
        _send = _lib.lookupFunction<_SendNative, _Send>('chessmate_sf_send'),
        _read = _lib.lookupFunction<_ReadNative, _Read>('chessmate_sf_read'),
        _free = _lib.lookupFunction<_FreeNative, _Free>('chessmate_sf_free'),
        shutdown =
            _lib.lookupFunction<_VoidNative, _Void>('chessmate_sf_shutdown');

  // ignore: unused_field
  final DynamicLibrary _lib;

  final void Function() start;
  final _Send _send;
  final _Read _read;
  final _Free _free;
  final void Function() shutdown;

  /// Opens the bridge library.
  ///
  /// Android ships it as a separate `.so`. On iOS it depends on how CocoaPods
  /// linked the pod: a dynamic framework keeps the symbols in
  /// `chessmate_engine.framework`, static linkage puts them in the app binary.
  /// Both are valid, so try the framework first and fall back to the process.
  static StockfishBindings open() {
    if (Platform.isAndroid) {
      return StockfishBindings._(DynamicLibrary.open('libchessmate_engine.so'));
    }
    try {
      return StockfishBindings._(
          DynamicLibrary.open('chessmate_engine.framework/chessmate_engine'));
    } on Object {
      return StockfishBindings._(DynamicLibrary.process());
    }
  }

  static bool? _available;

  /// True when the bridge is present. Lets callers fall back to the Dart engine
  /// on a platform where the native library was not built — including the host
  /// VM, where `flutter test` runs.
  ///
  /// Cached: the answer cannot change within a process, and probing it opens
  /// the library.
  static bool get isAvailable => _available ??= _probe();

  static bool _probe() {
    try {
      open();
      return true;
    } on Object {
      return false;
    }
  }

  void send(String command) {
    final ptr = command.toNativeUtf8();
    try {
      _send(ptr);
    } finally {
      calloc.free(ptr);
    }
  }

  /// Blocks until the engine emits a line, or returns null once it has stopped.
  ///
  /// Only ever call this from a dedicated isolate — it parks the calling thread.
  String? readLine() {
    final ptr = _read();
    if (ptr == nullptr) return null;
    try {
      return ptr.toDartString();
    } finally {
      _free(ptr);
    }
  }
}
