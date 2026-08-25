import 'dart:convert';
import 'dart:math';

import 'package:flutter/foundation.dart';
import 'package:http/http.dart' as http;
import 'package:shared_preferences/shared_preferences.dart';

/// The age brackets the server understands.
///
/// A bracket, never a birthdate: the product needs to know whether voice is
/// allowed, not when somebody was born, and storing the second to answer the
/// first creates a liability we would then have to protect and delete.
enum AgeBracket {
  under13('under_13'),
  under18('under_18'),
  adult('adult');

  const AgeBracket(this.wire);
  final String wire;
}

class Account {
  const Account({
    required this.id,
    required this.displayName,
    required this.isGuest,
    required this.mayUseVoice,
  });

  final String id;
  final String displayName;
  final bool isGuest;

  /// Decided by the server, never here. An old build must not be able to
  /// conclude for itself that a thirteen-year-old may use voice.
  final bool mayUseVoice;

  factory Account.fromJson(Map<String, dynamic> json) => Account(
        id: json['id'] as String,
        displayName: json['display_name'] as String,
        isGuest: json['is_guest'] == true,
        mayUseVoice: json['may_use_voice'] == true,
      );
}

/// Signs in and keeps the session.
class AuthClient extends ChangeNotifier {
  AuthClient({required this.baseUrl, http.Client? httpClient})
      : _http = httpClient ?? http.Client();

  static const _deviceKey = 'device_id';
  static const _refreshKey = 'refresh_token';

  final String baseUrl;
  final http.Client _http;

  String? _accessToken;
  Account? _account;
  String? _lastError;

  String? get accessToken => _accessToken;
  Account? get account => _account;
  String? get lastError => _lastError;
  bool get isSignedIn => _accessToken != null;

  /// A stable per-install identifier for guest accounts.
  ///
  /// The server treats this as unverified — which is exactly why guests never
  /// get rated play, leaderboards or voice. It keeps local progress attached to
  /// an account; it is not a claim about who anybody is.
  static Future<String> deviceId() async {
    final prefs = await SharedPreferences.getInstance();
    final existing = prefs.getString(_deviceKey);
    if (existing != null) return existing;

    final random = Random.secure();
    final id = List.generate(32, (_) {
      const alphabet = 'abcdefghijklmnopqrstuvwxyz0123456789';
      return alphabet[random.nextInt(alphabet.length)];
    }).join();
    await prefs.setString(_deviceKey, id);
    return id;
  }

  /// Signs in as a guest, creating the account on first run.
  Future<bool> signInAsGuest(AgeBracket bracket, {String? displayName}) async {
    return _exchange('device', await deviceId(), bracket, displayName);
  }

  Future<bool> _exchange(
    String provider,
    String token,
    AgeBracket bracket,
    String? displayName,
  ) async {
    try {
      final response = await _http
          .post(
            Uri.parse('$baseUrl/v1/auth/exchange'),
            headers: {'content-type': 'application/json'},
            body: jsonEncode({
              'provider': provider,
              'token': token,
              'age_bracket': bracket.wire,
              'display_name': ?displayName,
            }),
          )
          .timeout(const Duration(seconds: 10));

      if (response.statusCode != 200) {
        _lastError = _messageFrom(response.body) ?? 'Could not sign in.';
        notifyListeners();
        return false;
      }
      await _adopt(response.body);
      return true;
    } on Object {
      _lastError = 'Could not reach the server.';
      notifyListeners();
      return false;
    }
  }

  /// Exchanges a stored refresh token for a new session.
  ///
  /// A rejection here is final: the server revokes the whole chain when a token
  /// is reused, so retrying with the same one would only fail again.
  Future<bool> restore() async {
    try {
      final prefs = await SharedPreferences.getInstance();
      final refresh = prefs.getString(_refreshKey);
      if (refresh == null) return false;

      final response = await _http
          .post(
            Uri.parse('$baseUrl/v1/auth/refresh'),
            headers: {'content-type': 'application/json'},
            body: jsonEncode({'refresh_token': refresh}),
          )
          .timeout(const Duration(seconds: 10));

      if (response.statusCode != 200) {
        await prefs.remove(_refreshKey);
        return false;
      }
      await _adopt(response.body);
      return true;
    } on Object {
      return false;
    }
  }

  Future<void> _adopt(String body) async {
    final json = jsonDecode(body) as Map<String, dynamic>;
    _accessToken = json['access_token'] as String;
    _account = Account.fromJson(json['user'] as Map<String, dynamic>);
    _lastError = null;
    try {
      final prefs = await SharedPreferences.getInstance();
      await prefs.setString(_refreshKey, json['refresh_token'] as String);
    } on Object {
      // The session still works for this run.
    }
    notifyListeners();
  }

  static String? _messageFrom(String body) {
    try {
      return (jsonDecode(body) as Map<String, dynamic>)['message'] as String?;
    } on Object {
      return null;
    }
  }

  Future<void> signOut() async {
    _accessToken = null;
    _account = null;
    notifyListeners();
    try {
      final prefs = await SharedPreferences.getInstance();
      await prefs.remove(_refreshKey);
    } on Object {
      // Nothing to do.
    }
  }
}
