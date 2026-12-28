// The made-up songs' covers, drawn as plain shapes.
const svg = (inside) =>
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 640" width="640" height="640">${inside}</svg>`;

const lantern = (x, y, size, color) => `
  <circle cx="${x}" cy="${y}" r="${size * 1.9}" fill="${color}" opacity=".16"/>
  <rect x="${x - size * 0.7}" y="${y - size}" width="${size * 1.4}" height="${size * 2}" rx="${size * 0.55}" fill="${color}"/>
  <rect x="${x - size * 0.35}" y="${y - size * 1.12}" width="${size * 0.7}" height="${size * 0.16}" fill="#3a1d1a"/>
  <rect x="${x - size * 0.35}" y="${y + size * 0.96}" width="${size * 0.7}" height="${size * 0.16}" fill="#3a1d1a"/>`;

const ring = (r, width, color) =>
  `<circle cx="320" cy="330" r="${r}" fill="none" stroke="${color}" stroke-width="${width}"/>`;

export const covers = [
  svg(`
    <defs><linearGradient id="a" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="#1d1b3a"/><stop offset=".62" stop-color="#7a2f4b"/><stop offset="1" stop-color="#e0683c"/>
    </linearGradient></defs>
    <rect width="640" height="640" fill="url(#a)"/>
    <rect y="520" width="640" height="120" fill="#1a1430"/>
    ${lantern(180, 250, 62, "#ffb454")}${lantern(400, 170, 44, "#ff9a4d")}
    ${lantern(480, 360, 74, "#ffc56b")}${lantern(300, 410, 34, "#ff8a4a")}`),
  svg(`
    <defs><linearGradient id="b" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#0c1c33"/><stop offset="1" stop-color="#12556b"/>
    </linearGradient></defs>
    <rect width="640" height="640" fill="url(#b)"/>
    ${ring(250, 2, "#6fd3cf66")}${ring(190, 2, "#6fd3cf99")}
    <circle cx="320" cy="330" r="118" fill="#5fd0c5"/>
    <path d="M320 212a118 118 0 0 1 0 236 150 150 0 0 0 0-236" fill="#2f8f97"/>
    <circle cx="497" cy="153" r="20" fill="#f4f1de"/><circle cx="186" cy="463" r="11" fill="#f2a33a"/>`),
  svg(`
    <rect width="640" height="640" fill="#10233f"/><circle cx="450" cy="190" r="70" fill="#f1e3b8"/>
    <path d="M0 420h640v220H0z" fill="#1c4a6e"/><path d="M130 400h360l-50 80H180z" fill="#e8553d"/>
    <path d="M210 330h190v70H210z" fill="#f4f1de"/>`),
  svg(`
    <rect width="640" height="640" fill="#c9c3b6"/><path d="M90 640V250h150v390zM400 640V170h150v470z" fill="#8d8a83"/>
    <path d="M240 640V360h160v280z" fill="#6f6d69"/><circle cx="320" cy="300" r="92" fill="#4f8a5b"/>
    <circle cx="165" cy="210" r="62" fill="#6aa86f"/><circle cx="475" cy="130" r="70" fill="#3f7350"/>`),
];
