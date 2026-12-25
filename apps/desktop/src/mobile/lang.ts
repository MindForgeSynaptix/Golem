// Než se telefon spojí s počítačem a převezme jazyk Golema, platí jazyk telefonu. Musí běžet dřív než `i18n.ts`.
if (!localStorage.getItem("golem.lang")) localStorage.setItem("golem.lang", /^(cs|sk)/i.test(navigator.language) ? "cs" : "en");
export {};
