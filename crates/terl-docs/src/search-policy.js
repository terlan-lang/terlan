function $terlan$equal(left, right) {
	if (left === right) return true;
	if (Array.isArray(left) || Array.isArray(right)) {
		return Array.isArray(left) && Array.isArray(right) && left.length === right.length && left.every((value, index) => $terlan$equal(value, right[index]));
	}
	if (left === null || right === null || typeof left !== "object" || typeof right !== "object" || Object.getPrototypeOf(left) !== Object.prototype || Object.getPrototypeOf(right) !== Object.prototype) {
		return false;
	}
	const leftKeys = Object.keys(left);
	const rightKeys = Object.keys(right);
	return leftKeys.length === rightKeys.length && leftKeys.every((key) => Object.prototype.hasOwnProperty.call(right, key) && $terlan$equal(left[key], right[key]));
}
function contains_score(value, term, weight) {
	return value.includes(term) ? weight : 0;
}
export function score_term(title, description, section, content, term) {
	return title_score(title, term) + contains_score(section, term, 8) + contains_score(description, term, 5) + contains_score(content, term, 1);
}
function title_score(title, term) {
	return $terlan$equal(title, term) ? 40 : title.includes(term) ? 20 : 0;
}
