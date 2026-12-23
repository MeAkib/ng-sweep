import { NgModule } from '@angular/core';
import { WidgetsModule } from './misc.module';
@NgModule({ exports: [WidgetsModule] })   // kept: imported by AppModule and FeatureModule
export class SharedModule {}
