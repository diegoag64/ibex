function bucket(key, a, low, high) {
    let mid;
    while (low < high) {
        mid = low + ((high - low) >> 1);
        if (key < a[mid]) high = mid - 1;
        else if (key >= a[mid + 1]) low = mid + 1;
        else {
            low = mid;
            break;
        }
    }
    return 1 / low;
}
const a = [0, 3, 8, 12, 14, 19, 25, 31, 36, 41];
let seen = "";
for (const key of [0, 2, 3, 9, 14, 18, 29, 32, NaN, Infinity]) {
    seen += bucket(key, a, 0, 8) + "|";
}
seen += bucket(-10, a, -0, 1) + "|";
const sparse = [0, 2, , 9, 12];
let reads = 0;
Object.defineProperty(sparse, 2, {get() { reads++; return 6 }});
seen += bucket(7, sparse, 0, 3) + "|";
seen += bucket(7, new Float64Array([0, 2, 6, 9, 12]), 0, 3) + "|";
seen += bucket(3, a, 0.5, 3) + "|" + reads;
print(seen);
