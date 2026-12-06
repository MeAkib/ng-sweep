import { Component, input } from '@angular/core';
// Created dynamically with setInput(): no template usage, but referenced in code.
@Component({ selector: 'app-dialog', template: '<h2>{{ heading() }}</h2>' })
export class DialogComponent { heading = input(''); }
