import { Component, input } from '@angular/core';
// Only renders itself recursively; nothing else uses it.
@Component({
  selector: 'app-tree-node',
  template: `@for (c of node().children; track c) { <app-tree-node [node]="c" /> }`,
})
export class TreeNodeComponent { node = input<any>(); }
