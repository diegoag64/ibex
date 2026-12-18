function makeWalk(owners, states, entries, marker) {
    return function walk(...args) {
        const node = args[0];
        for (let i = 0; i < owners.length; i++) {
            if (states[i] === null) {
                const result = entries[i]?.apply(owners[i], args);
                if (result === false) states[i] = node;
                else if (result === marker) states[i] = marker;
                else if (result !== undefined) return result;
            }
        }
    };
}

const owners = Array(12).fill(1);
const flags = Array(12).fill(null);
const entries = Array(12).fill(undefined);
const calls = [], marker = {};
entries[4] = function (node) {
    calls.push(node);
    entries[9] = () => "late";
    return false;
};
const walk = makeWalk(owners, flags, entries, marker);
print(walk("first"), walk("second"), flags[4], calls.join("-"));
entries[3] = () => { owners.length = 4; };
print(walk("third"));
owners.length = 12;
delete entries[3];
delete entries[2];
const proto = Object.create(Array.prototype);
Object.defineProperty(proto, "2", { get() { calls.push("getter"); return () => marker; } });
Object.setPrototypeOf(entries, proto);
print(walk("fourth"), flags[2] === marker, calls.join("-"));
const states = [null, null];
print(makeWalk([0, 0], states, [null, undefined], undefined)(0), states[0] === undefined, states[1] === undefined);
