"use strict";

// Build the JSON response for a live vehicle map from the latest fixes.
// The viewport and freshness window change as the client polls.
const vehicles = [];
for (let i = 0; i < 1024; i++) {
  vehicles.push({
    id: "bus-" + i, route: i % 37, age: i % 90,
    lat: 37.31 + (i * 137 % 41000) / 100000,
    lon: -122.5 + (i * 241 % 37000) / 100000,
    speed: (i * 13 % 275) / 10,
  });
}

function benchMain() {
  let digest = 0;
  for (let poll = 0; poll < 12; poll++) {
    const west = -122.49 + poll / 100;
    const features = [];
    for (const v of vehicles) {
      if (v.age + poll > 70 || v.lon < west || v.lon > west + 0.19) continue;
      features.push({
        type: "Feature", id: v.id,
        geometry: {type: "Point", coordinates: [v.lon, v.lat]},
        properties: {route: v.route, speed: v.speed},
      });
    }
    const body = JSON.stringify({type: "FeatureCollection", features});
    digest += body.length;
    // Sample bytes across each response, including its coordinate and metadata fields.
    for (let j = 0; j < body.length; j += 127) digest = (Math.imul(digest, 31) + body.charCodeAt(j)) | 0;
  }
  return digest;
}
