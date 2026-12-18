import { Component, input } from '@angular/core';
// Public API through `import { X }` + `export { X }` in lib/index.ts.
@Component({ selector: 'ui-badge', template: '<span><ng-content /></span>' })
export class BadgeComponent { tone = input('neutral'); }
