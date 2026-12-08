// carhud page: receives the client script's SendNUIMessage tables.
const hud = document.getElementById("hud");
const arc = document.getElementById("arc");
const el = (id) => document.getElementById(id);
const LENGTH = arc.getTotalLength();
const MAX = { kmh: 240, mph: 150 };

arc.style.strokeDasharray = `${LENGTH}`;
arc.style.strokeDashoffset = `${LENGTH}`;

window.addEventListener("message", (event) => {
  const s = event.data;
  if (!s || !s.show) {
    hud.classList.add("hidden");
    return;
  }
  hud.classList.remove("hidden");
  el("speed").textContent = s.speed;
  el("units").textContent = s.units === "mph" ? "mph" : "km/h";
  el("dir").textContent = s.dir;
  el("deg").textContent = `${s.deg}°`;
  el("seat").textContent = s.seat || "";
  const max = MAX[s.units] || 240;
  const f = Math.min(s.speed / max, 1);
  arc.style.strokeDashoffset = `${LENGTH * (1 - f)}`;
  arc.classList.toggle("hot", f > 0.8);
});
