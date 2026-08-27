import 'package:firebase_core/firebase_core.dart';
import 'package:flutter/foundation.dart';

/// Firebase project credentials for `chessmate-35e7d`.
///
/// Equivalent to what `flutterfire configure` generates, written from
/// `android/app/google-services.json` and `ios/Runner/GoogleService-Info.plist`
/// so the three stay in step. Re-running `flutterfire configure` overwrites
/// this file, which is fine — it produces the same values.
///
/// These keys are not secret in the usual sense: an API key in a mobile app is
/// a project identifier, and access is controlled by Firebase security rules
/// rather than by keeping it hidden. They ship inside every copy of the app.
///
/// [maybeCurrent] returning null is still a supported state — see
/// [FirebaseServices]. It is what a build with no project configured looks
/// like, and the app must stay fully playable in it.
abstract final class DefaultFirebaseOptions {
  /// The options for this platform, or null where Firebase is not set up.
  static FirebaseOptions? get maybeCurrent {
    if (kIsWeb) return null;
    return switch (defaultTargetPlatform) {
      TargetPlatform.android => android,
      TargetPlatform.iOS => ios,
      // macOS, Windows and Linux have no app registered against this project.
      // Returning null there leaves the app running with Firebase off rather
      // than initialising against somebody else's platform config.
      _ => null,
    };
  }

  static const FirebaseOptions android = FirebaseOptions(
    apiKey: 'AIzaSyAGmE47PqCHFPNmyWwtb1kF3mEw_k6s23I',
    appId: '1:336206871995:android:e5261829886e895ddf589e',
    messagingSenderId: '336206871995',
    projectId: 'chessmate-35e7d',
    storageBucket: 'chessmate-35e7d.firebasestorage.app',
  );

  static const FirebaseOptions ios = FirebaseOptions(
    apiKey: 'AIzaSyCmcL-HaWgctNg9XL7hV3rrbMgdLw8-fWE',
    appId: '1:336206871995:ios:2d77b0e427832604df589e',
    messagingSenderId: '336206871995',
    projectId: 'chessmate-35e7d',
    storageBucket: 'chessmate-35e7d.firebasestorage.app',
    iosBundleId: 'in.vickapp.chessmate',
  );
}
