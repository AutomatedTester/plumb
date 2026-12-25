// A form that has been sent says so, and is not sent twice.
document.addEventListener("submit", ({ target, submitter }) => {
  if (!submitter?.dataset.busy || target.hasAttribute("hx-post")) return;
  submitter.dataset.idle = submitter.textContent;
  submitter.textContent = submitter.dataset.busy;
  submitter.disabled = true;
});

// Back may show the page as it was left.
window.addEventListener("pageshow", () => {
  for (const button of document.querySelectorAll("[data-idle]")) {
    button.textContent = button.dataset.idle;
    button.disabled = false;
    delete button.dataset.idle;
  }
});

document.addEventListener("click", ({ target }) => {
  if (target.closest("[data-reload]")) location.reload();
});

// The basket changes in place. When that fails, nothing on it has changed.
const problem = () => document.getElementById("problem");
document.addEventListener("htmx:beforeRequest", () => {
  problem().hidden = true;
  problem().replaceChildren();
});
for (const failure of ["htmx:responseError", "htmx:sendError"]) {
  document.addEventListener(failure, () => {
    const text = document.createElement("p");
    text.textContent = "Something went wrong. Try again in a moment.";
    problem().replaceChildren(text);
    problem().hidden = false;
  });
}
