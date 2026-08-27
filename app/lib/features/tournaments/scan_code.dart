import 'package:flutter/material.dart';
import 'package:mobile_scanner/mobile_scanner.dart';

import '../home/home_style.dart';
import 'share_code.dart';

/// Points the camera at somebody else's code.
///
/// Returns the code, never the raw scan: what the camera saw might be a link,
/// a bare code, or somebody's wifi QR, and the screen that asked wants one
/// thing. Anything that is not a code is ignored rather than returned for the
/// caller to puzzle over.
class ScanCodePage extends StatefulWidget {
  const ScanCodePage({super.key, this.title = 'Scan a code'});

  final String title;

  static Future<String?> show(BuildContext context, {String? title}) =>
      Navigator.of(context).push<String>(
        MaterialPageRoute<String>(
          builder: (_) => ScanCodePage(title: title ?? 'Scan a code'),
        ),
      );

  @override
  State<ScanCodePage> createState() => _ScanCodePageState();
}

class _ScanCodePageState extends State<ScanCodePage> {
  final _controller = MobileScannerController(
    detectionSpeed: DetectionSpeed.noDuplicates,
  );

  /// Set once a code has been taken, so a camera that keeps firing cannot pop
  /// the route twice.
  bool _done = false;

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  void _onDetect(BarcodeCapture capture) {
    if (_done) return;
    for (final barcode in capture.barcodes) {
      final code = JoinLinks.codeFrom(barcode.rawValue ?? '');
      if (code == null) continue;
      _done = true;
      Navigator.of(context).pop(code);
      return;
    }
  }

  @override
  Widget build(BuildContext context) => Scaffold(
        backgroundColor: ground,
        appBar: AppBar(
          backgroundColor: ground,
          foregroundColor: buff,
          elevation: 0,
          title: Text(widget.title),
        ),
        body: Stack(
          fit: StackFit.expand,
          children: [
            MobileScanner(controller: _controller, onDetect: _onDetect),
            // A frame rather than instructions: where to point the camera is
            // the only thing anybody needs to be told here.
            Center(
              child: Container(
                width: 230,
                height: 230,
                decoration: BoxDecoration(
                  border: Border.all(color: brass, width: 3),
                  borderRadius: BorderRadius.circular(16),
                ),
              ),
            ),
            Align(
              alignment: Alignment.bottomCenter,
              child: Padding(
                padding: const EdgeInsets.fromLTRB(32, 0, 32, 48),
                child: Text(
                  'Point at the code on the other phone.',
                  textAlign: TextAlign.center,
                  style: TextStyle(
                    color: buff,
                    fontSize: 14,
                    shadows: [
                      Shadow(color: ground.withValues(alpha: 0.9), blurRadius: 8),
                    ],
                  ),
                ),
              ),
            ),
          ],
        ),
      );
}
