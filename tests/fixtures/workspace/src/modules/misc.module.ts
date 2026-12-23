import { NgModule } from '@angular/core';
@NgModule({}) export class WidgetsModule {}       // kept: exported by SharedModule
@NgModule({}) export class ProvidersModule {}     // kept: importProvidersFrom
@NgModule({}) export class ConstModule {}         // kept: const array
@NgModule({}) export class StoryOnlyModule {}     // kept: used in a Storybook file
@NgModule({}) export class StepperExtrasModule {} // kept: imported by a used standalone component
@NgModule({}) export class DashboardWidgetsModule {} // only imported by an unused component: unused-ngmodule
@NgModule({ imports: [OrphanHelperModule] })
export class OrphanModule {}                      // nothing imports it: unused-ngmodule
@NgModule({}) export class OrphanHelperModule {}  // only imported by OrphanModule: unused-ngmodule
@NgModule({ imports: [PongModule] }) export class PingModule {} // import each other only: unused-ngmodule
@NgModule({ imports: [PingModule] }) export class PongModule {} // unused-ngmodule
@NgModule({}) export class TestOnlyModule {}      // only used in a spec file: unused-ngmodule
