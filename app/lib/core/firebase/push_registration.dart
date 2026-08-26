import 'dart:convert';
import 'dart:io' as io;

import 'package:http/http.dart' as http;

import 'firebase_services.dart';

/// Tells the server where to reach this device.
///
/// Registration is tied to the signed-in account rather than the install: the
/// same phone handed to somebody else must stop receiving the previous owner's
/// notifications, which is why sign-out forgets the token rather than merely
/// stopping the app from reading it.
class PushRegistration {
  PushRegistration({
    required this.baseUrl,
    required this.accessToken,
    http.Client? httpClient,
    FirebaseServices? firebase,
  })  : _http = httpClient ?? http.Client(),
        _firebase = firebase ?? FirebaseServices.instance;

  final String baseUrl;
  final String accessToken;
  final http.Client _http;
  final FirebaseServices _firebase;

  /// Asks for permission if it has not been given, then registers.
  ///
  /// Returns false when Firebase is absent, permission was refused, or the
  /// server could not be reached. None of those is an error worth showing:
  /// notifications are a nicety and the app works without them.
  Future<bool> enable() async {
    final token = _firebase.pushToken ?? await _firebase.enablePush();
    if (token == null) return false;
    return _send('/v1/push/register', {
      'token': token,
      'platform': io.Platform.isIOS ? 'ios' : 'android',
    });
  }

  /// Called on sign-out.
  Future<void> forget() async {
    final token = _firebase.pushToken;
    if (token == null) return;
    await _send('/v1/push/forget', {'token': token});
  }

  Future<bool> _send(String path, Map<String, dynamic> body) async {
    try {
      final response = await _http
          .post(
            Uri.parse('$baseUrl$path'),
            headers: {
              'content-type': 'application/json',
              'authorization': 'Bearer $accessToken',
            },
            body: jsonEncode(body),
          )
          .timeout(const Duration(seconds: 10));
      return response.statusCode < 300;
    } on Object {
      return false;
    }
  }
}
