(function () {
  var ENDPOINT = 'https://api.chessmate.vickyapp.in/v1/account/deletion-requests';

  var form = document.getElementById('form');
  var button = document.getElementById('submit');
  var result = document.getElementById('result');

  function show(kind, html) {
    result.className = 'result shown ' + kind;
    result.innerHTML = html;
  }

  form.addEventListener('submit', function (event) {
    event.preventDefault();

    var email = document.getElementById('email').value.trim();
    var confirmed = document.getElementById('confirm').checked;

    // Checked here as well as on the server, so the answer is immediate.
    if (!email || email.indexOf('@') < 1 || email.lastIndexOf('.') < email.indexOf('@')) {
      show('bad', '<p>Please give an email address we can reply to.</p>');
      return;
    }
    if (!confirmed) {
      show('bad', '<p>Please confirm you understand this cannot be undone.</p>');
      return;
    }

    button.disabled = true;
    button.textContent = 'Sending…';

    fetch(ENDPOINT, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        email: email,
        account_ref: document.getElementById('account_ref').value.trim(),
        reason: document.getElementById('reason').value
      })
    })
      .then(function (response) {
        return response.json().then(function (body) {
          return { ok: response.ok, body: body };
        });
      })
      .then(function (outcome) {
        if (!outcome.ok) {
          throw new Error(outcome.body && outcome.body.message ? outcome.body.message : 'That did not go through.');
        }
        form.querySelectorAll('input, select, button').forEach(function (el) { el.disabled = true; });
        show(
          'ok',
          '<p><strong>Your request has been recorded.</strong></p>' +
          '<p>Reference <code>' + String(outcome.body.request_id) + '</code>. ' +
          'You will hear back at the address you gave, and the deletion is completed within 30 days. ' +
          'Keep this reference if you need to ask about it.</p>'
        );
      })
      .catch(function (error) {
        button.disabled = false;
        button.textContent = 'Request deletion';
        show(
          'bad',
          '<p><strong>That did not go through.</strong> ' + String(error.message) + '</p>' +
          '<p>Please email <a href="mailto:vigneshsrinivasan772@gmail.com">vigneshsrinivasan772@gmail.com</a> ' +
          'instead — a request by email is handled exactly the same way.</p>'
        );
      });
  });
})();
