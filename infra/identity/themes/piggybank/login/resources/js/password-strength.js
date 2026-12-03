/* Live password-strength meter for the registration page (UI-02). It only guides the person: the realm password
   policy (8+ characters, an uppercase letter, a symbol, not the email) is enforced by the issuer on submit. Nothing is
   stored or sent anywhere by this script. */
(function () {
  "use strict";
  /* P6: text follows the page language the issuer chose (pt-BR default, en, es). */
  var TEXT = {
    en: {
      length: "At least 8 characters", upper: "An uppercase letter", symbol: "A symbol, such as ! or -",
      weak: "Weak", good: "Good", strong: "Strong", meter: "Password strength",
      intro: "First, create your sign-in. Next, you choose an account and give your details in the app. Your password is only entered here, with the sign-in service.",
      empty: "Password strength: not set. Use 8 or more characters with an uppercase letter and a symbol.",
      status: "Password strength: {label} ({met} of {total} requirements met)"
    },
    pt: {
      length: "Pelo menos 8 caracteres", upper: "Uma letra maiúscula", symbol: "Um símbolo, como ! ou -",
      weak: "Fraca", good: "Boa", strong: "Forte", meter: "Força da senha",
      intro: "Primeiro, crie seu acesso. Depois, você escolhe uma conta e informa seus dados no app. Sua senha só é digitada aqui, no serviço de acesso.",
      empty: "Força da senha: não definida. Use 8 ou mais caracteres com uma letra maiúscula e um símbolo.",
      status: "Força da senha: {label} ({met} de {total} requisitos atendidos)"
    },
    es: {
      length: "Al menos 8 caracteres", upper: "Una letra mayúscula", symbol: "Un símbolo, como ! o -",
      weak: "Débil", good: "Buena", strong: "Fuerte", meter: "Seguridad de la contraseña",
      intro: "Primero, crea tu acceso. Después, eliges una cuenta y das tus datos en la app. Tu contraseña solo se ingresa aquí, en el servicio de acceso.",
      empty: "Seguridad de la contraseña: sin definir. Usa 8 o más caracteres con una letra mayúscula y un símbolo.",
      status: "Seguridad de la contraseña: {label} ({met} de {total} requisitos cumplidos)"
    }
  };
  var language = (document.documentElement.getAttribute("lang") || "pt-BR").slice(0, 2).toLowerCase();
  var T = TEXT[language] || TEXT.pt;
  var RULES = [
    { id: "length", text: T.length, test: function (v) { return v.length >= 8; } },
    { id: "upper", text: T.upper, test: function (v) { return /[A-Z]/.test(v); } },
    { id: "symbol", text: T.symbol, test: function (v) { return /[^A-Za-z0-9]/.test(v); } }
  ];
  function label(met, length) {
    if (met < RULES.length) return T.weak;
    return length >= 12 ? T.strong : T.good;
  }
  function setup() {
    if (document.body.getAttribute("data-page-id") !== "login-register") return;
    var input = document.getElementById("password");
    if (!input) return;
    var form = document.getElementById("kc-register-form");
    if (form && !document.querySelector(".pb-intro")) {
      var intro = document.createElement("p");
      intro.className = "pb-intro";
      intro.textContent = T.intro;
      form.parentNode.insertBefore(intro, form);
    }
    var box = document.createElement("div");
    box.className = "pb-strength";
    box.id = "pb-password-strength";
    var meter = document.createElement("meter");
    meter.min = 0;
    meter.max = RULES.length + 1;
    meter.low = RULES.length;
    meter.high = RULES.length + 1;
    meter.optimum = RULES.length + 1;
    meter.value = 0;
    meter.setAttribute("aria-label", T.meter);
    var status = document.createElement("p");
    status.setAttribute("role", "status");
    status.setAttribute("aria-live", "polite");
    status.id = "pb-password-strength-text";
    var list = document.createElement("ul");
    var items = RULES.map(function (r) {
      var li = document.createElement("li");
      li.textContent = r.text;
      li.setAttribute("data-rule", r.id);
      li.setAttribute("data-met", "false");
      list.appendChild(li);
      return li;
    });
    box.appendChild(meter);
    box.appendChild(status);
    box.appendChild(list);
    var anchor = document.getElementById("input-error-container-password") || input.parentNode;
    anchor.parentNode.insertBefore(box, anchor.nextSibling);
    var described = input.getAttribute("aria-describedby");
    input.setAttribute("aria-describedby", (described ? described + " " : "") + "pb-password-strength-text");
    function update() {
      var v = input.value;
      var met = 0;
      RULES.forEach(function (r, i) {
        var ok = r.test(v);
        if (ok) met += 1;
        items[i].setAttribute("data-met", ok ? "true" : "false");
      });
      var strong = met === RULES.length && v.length >= 12;
      meter.value = v.length === 0 ? 0 : met + (strong ? 1 : 0);
      status.textContent = v.length === 0
        ? T.empty
        : T.status.replace("{label}", label(met, v.length)).replace("{met}", met).replace("{total}", RULES.length);
    }
    input.addEventListener("input", update);
    update();
  }
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", setup);
  else setup();
})();
