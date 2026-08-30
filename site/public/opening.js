/* The hero board plays the opening of the Italian Game.
 *
 * The board is the one place this site is allowed to be showy, so it is the
 * only thing that moves. A move lights where the piece left and where it
 * arrived — which is what a real board looks like after a move, and what the
 * app itself draws — and the score builds alongside it in notation.
 *
 * Nothing here depends on the animation: the squares are in the HTML, so with
 * JavaScript off, or motion turned down, the board is still a board.
 */
(function () {
  var board = document.getElementById('board');
  var score = document.getElementById('score');
  if (!board || !score) return;

  var MOVES = [
    { from: 'e2', to: 'e4', number: '1.', san: 'e4' },
    { from: 'e7', to: 'e5', number: '', san: 'e5' },
    { from: 'g1', to: 'f3', number: '2.', san: 'Nf3' },
    { from: 'b8', to: 'c6', number: '', san: 'Nc6' },
    { from: 'f1', to: 'c4', number: '3.', san: 'Bc4' }
  ];

  var MOVE_MS = 1150;
  var HOLD_MS = 2600;

  function square(name) { return document.getElementById('sq-' + name); }

  function clear() {
    var lit = board.querySelectorAll('.lit');
    for (var i = 0; i < lit.length; i++) {
      lit[i].classList.remove('lit', 'from', 'to');
    }
  }

  function light(move) {
    var from = square(move.from);
    var to = square(move.to);
    if (from) { from.classList.add('from', 'lit'); }
    if (to) { to.classList.add('to', 'lit'); }
  }

  function notation(upTo) {
    var text = '';
    for (var i = 0; i <= upTo; i++) {
      var m = MOVES[i];
      text += (m.number ? ' ' + m.number : '') + ' ' + m.san;
    }
    return text.trim();
  }

  // Motion turned down: show the position the sequence arrives at, and the
  // whole score, rather than nothing at all.
  var still = window.matchMedia && window.matchMedia('(prefers-reduced-motion: reduce)');
  if (still && still.matches) {
    light(MOVES[MOVES.length - 1]);
    score.textContent = notation(MOVES.length - 1);
    return;
  }

  var index = 0;
  function step() {
    if (index >= MOVES.length) {
      index = 0;
      setTimeout(function () { clear(); score.textContent = ''; step(); }, HOLD_MS);
      return;
    }
    clear();
    light(MOVES[index]);
    // The move just played is the one worth looking at, so it alone is brass.
    var played = MOVES[index];
    var before = notation(index - 1);
    score.innerHTML =
      (before ? before + ' ' : '') +
      '<b>' + (played.number ? played.number + ' ' : '') + played.san + '</b>';
    index++;
    setTimeout(step, MOVE_MS);
  }

  // Only run while the board is actually on screen.
  if (window.IntersectionObserver) {
    var started = false;
    new IntersectionObserver(function (entries) {
      if (entries[0].isIntersecting && !started) { started = true; step(); }
    }, { threshold: 0.25 }).observe(board);
  } else {
    step();
  }
})();
