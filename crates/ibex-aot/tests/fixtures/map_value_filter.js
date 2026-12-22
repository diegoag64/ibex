function matches(map, needle) {
    let ids = "";
    for (const item of map.values()) {
        if (item.category === needle) ids += item.id + ",";
    }
    return ids;
}

const rows = new Map();
for (let i = 0; i < 80; ++i) {
    rows.set(i, {category: i % 17 === 0 ? "cat" : "dog", id: i});
}
const results = [matches(rows, "cat"), matches(rows, "fox")];
rows.delete(34);
rows.set(80, {category: "écu", id: "latin"});
rows.set(81, {category: "猫", id: "wide"});
rows.set(82, {category: 7, id: "number"});
results.push(matches(rows, ["c", "at"].join("")), matches(rows, "écu"), matches(rows, "猫"), matches(rows, 7));

let gets = 0;
rows.set(83, {get category() {
    ++gets;
    rows.clear();
    rows.set(84, {category: "cat", id: "added"});
    return "cat";
}, id: "getter"});
results.push(matches(rows, "cat"), gets);

const custom = {values() { return [
    {category: "dog", id: 1}, {category: "cat", id: 2}
]; }};
results.push(matches(custom, "cat"));
rows.set(85, {get category() { throw "getter threw"; }});
try { matches(rows, "cat"); } catch (e) { results.push(e); }
console.log(results.join("|"));
