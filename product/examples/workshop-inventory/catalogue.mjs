// Fictional workshop's catalogue photo-quality rubric, not equipment control.
// Intentionally specific to this workshop; do not build a procedural engine for it.
const finishPoints = [0, 4, 14, 26, 40];
const coveragePoints = [0, 9, 24, 43, 60];
export function score({ surfaces, completeness }) {
  return { points: finishPoints[surfaces - 1] + coveragePoints[completeness - 1] };
}
