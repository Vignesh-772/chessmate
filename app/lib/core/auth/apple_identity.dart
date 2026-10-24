import 'package:flutter/foundation.dart';
import 'package:sign_in_with_apple/sign_in_with_apple.dart';

/// What the Sign in with Apple sheet handed back.
///
/// [displayName] is only ever present on the first authorisation for this app.
/// Apple sends the name once and never again — not on a later sign-in, and
/// never inside the id token — so it travels to the server beside the token.
typedef AppleAttempt = ({String? idToken, String? displayName, bool cancelled});

/// A source of Apple identity tokens.
///
/// The same seam as `GoogleIdentitySource`, for the same reasons: nothing above
/// it imports the plugin, and the plugin has no platform channel under
/// `flutter_test`, so this is what makes the flow testable.
abstract interface class AppleIdentitySource {
  /// Whether to offer Sign in with Apple on this device at all.
  Future<bool> get isAvailable;

  /// Shows Apple's sheet.
  Future<AppleAttempt> signIn();
}

/// The real one, backed by the plugin.
class PluginAppleIdentitySource implements AppleIdentitySource {
  const PluginAppleIdentitySource();

  /// iOS only. App Review requires Apple beside Google on iOS (guideline 4.8);
  /// on Android it would need the web flow and a Services ID, and buys nothing.
  @override
  Future<bool> get isAvailable async {
    if (kIsWeb || defaultTargetPlatform != TargetPlatform.iOS) return false;
    try {
      return await SignInWithApple.isAvailable();
    } on Object {
      return false;
    }
  }

  @override
  Future<AppleAttempt> signIn() async {
    try {
      // The email is asked for so it appears in the id token, where the server
      // uses it — only when Apple has verified it and it is not a private relay
      // address — to land a player who first signed in with Google under the
      // same address on that same account. The account is still keyed on
      // Apple's subject, never on the address.
      final credential = await SignInWithApple.getAppleIDCredential(
        scopes: const [
          AppleIDAuthorizationScopes.fullName,
          AppleIDAuthorizationScopes.email,
        ],
      );
      final name = [credential.givenName, credential.familyName]
          .whereType<String>()
          .map((part) => part.trim())
          .where((part) => part.isNotEmpty)
          .join(' ');
      return (
        idToken: credential.identityToken,
        displayName: name.isEmpty ? null : name,
        cancelled: false,
      );
    } on SignInWithAppleAuthorizationException catch (e) {
      return (
        idToken: null,
        displayName: null,
        cancelled: e.code == AuthorizationErrorCode.canceled,
      );
    } on Object {
      return (idToken: null, displayName: null, cancelled: false);
    }
  }
}
