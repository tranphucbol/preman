/* global window, document, MutationObserver */
window.__PREMAN_E2E_CANVASES__ = [];
(function () {
  var seen = window.__PREMAN_E2E_CANVASES__;
  var note = function () {
    var canvas = document.documentElement.style.getPropertyValue("--color-canvas").trim();
    if (canvas && canvas !== seen[seen.length - 1]) seen.push(canvas);
  };
  var start = function () {
    note();
    new MutationObserver(note).observe(document.documentElement, { attributes: true, attributeFilter: ["style"] });
  };
  if (document.documentElement) start();
  else document.addEventListener("readystatechange", start, { once: true });
})();
