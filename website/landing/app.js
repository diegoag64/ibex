const theme = document.querySelector(".theme");
function setTheme(dark) {
  document.body.classList.toggle("dark", dark);
  theme.setAttribute("aria-pressed", String(dark));
  const label = dark ? "Use light theme" : "Use dark theme";
  theme.setAttribute("aria-label", label);
  theme.title = label;
}
setTheme(false);
try {
  setTheme(localStorage.getItem("ibex-theme") === "dark");
} catch {}
theme.addEventListener("click", () => {
  const dark = !document.body.classList.contains("dark");
  setTheme(dark);
  try {
    localStorage.setItem("ibex-theme", dark ? "dark" : "light");
  } catch {}
});
const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
const results = document.querySelector("#boundary-results");
const description = document.querySelector(".boundary-description");

if ("IntersectionObserver" in window && !reducedMotion.matches) {
  const charts = new IntersectionObserver(
    (entries) => {
      for (const { target, isIntersecting } of entries) {
        if (!isIntersecting) continue;
        target.classList.add("chart-revealed");
        charts.unobserve(target);
      }
    },
    { threshold: 0.12 },
  );
  charts.observe(document.querySelector('[data-testid="v8-jitless-results"]'));
  charts.observe(results);
}

const tabs = [...document.querySelectorAll(".boundary-card [role=tab]")];
const panels = [...results.children];
let fade;

function render(tab) {
  results.setAttribute("aria-labelledby", tab.id);
  for (const panel of panels) {
    panel.hidden = panel.dataset.tab !== tab.id;
    if (!panel.hidden) description.textContent = panel.dataset.detail;
  }
  results.removeAttribute("aria-busy");
}

async function select(tab) {
  if (tab.getAttribute("aria-selected") === "true") return;
  for (const item of tabs) {
    item.setAttribute("aria-selected", String(item === tab));
    item.tabIndex = item === tab ? 0 : -1;
  }
  fade?.cancel();
  if (reducedMotion.matches) return render(tab);

  results.setAttribute("aria-busy", "true");
  fade = results.animate([{ opacity: 1 }, { opacity: 0 }], {
    duration: 110,
    easing: "ease-out",
  });
  try {
    await fade.finished;
  } catch {
    // A newer tab selection or a motion preference change cancelled the fade.
    return;
  }
  render(tab);
}

tabs.forEach((tab, i) => {
  tab.addEventListener("click", () => select(tab));
  tab.addEventListener("keydown", (e) => {
    let next;
    if (e.key === "ArrowRight") next = (i + 1) % tabs.length;
    if (e.key === "ArrowLeft") next = (i + tabs.length - 1) % tabs.length;
    if (e.key === "Home") next = 0;
    if (e.key === "End") next = tabs.length - 1;
    if (next !== undefined) {
      e.preventDefault();
      tabs[next].focus();
      select(tabs[next]);
    }
  });
});
reducedMotion.addEventListener("change", () => {
  if (reducedMotion.matches) {
    fade?.cancel();
    render(tabs.find((tab) => tab.getAttribute("aria-selected") === "true"));
  }
});

// Replay footer entrances on each visit; reveal the logo once. Pause off-screen drift.
const footerScene = document.querySelector(".footer-scene");
const heroMark = document.querySelector(".hero-mark");
if ("IntersectionObserver" in window) {
  footerScene.classList.add("motion-ready");
  heroMark.classList.add("motion-ready");
  const observer = new IntersectionObserver(
    (entries) => {
      for (const { target, isIntersecting } of entries) {
        target.classList.toggle("is-visible", isIntersecting);
        if (isIntersecting) target.classList.add("has-entered");
        else if (target === footerScene) target.classList.remove("has-entered");
      }
    },
    { threshold: 0.08 },
  );
  observer.observe(footerScene);
  observer.observe(heroMark);
} else {
  footerScene.classList.add("has-entered", "is-visible");
  heroMark.classList.add("is-visible");
}
