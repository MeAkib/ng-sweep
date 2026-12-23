import { NgModule } from '@angular/core';
import { SharedModule } from '../shared.module';
@NgModule({ imports: [SharedModule] })    // kept: lazy-loaded
export class FeatureModule {}
