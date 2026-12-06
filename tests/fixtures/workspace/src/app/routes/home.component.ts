import { Component, input } from '@angular/core';
@Component({ selector: 'app-home', template: '<p>home</p>' })
export class HomeComponent { tab = input(''); /* bound by the router: not reported */ }
