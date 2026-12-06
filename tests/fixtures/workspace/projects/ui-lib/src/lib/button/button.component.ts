import { Component, input } from '@angular/core';
// Not used in this workspace, but part of the library's public API.
@Component({ selector: 'ui-button', template: '<button><ng-content /></button>' })
export class ButtonComponent { variant = input('primary'); }
