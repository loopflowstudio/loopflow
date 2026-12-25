Loopflow Desktop now subscribes to `session.get` on the Machine that holds the
Session. A peer server that has not been upgraded answers that subscription with
an error until it is upgraded, so upgrade peer Machines together.
